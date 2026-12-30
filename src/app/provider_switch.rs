//! Provider switching on a started session. A different-provider pick on a
//! provider-locked session opens the confirmation dialog in
//! `provider_switch_dialog.rs`; confirming runs this pipeline:
//!
//! 1. The transcript the target provider has never seen — everything for a
//!    first-time target, or the delta past a suspended session's recorded
//!    boundary — becomes candidate context.
//! 2. A resumed target still receives the missed work verbatim in a
//!    `goddard-session-context` envelope. A fresh start instead receives
//!    the user's messages verbatim plus a compact per-turn index of
//!    representative spans Jev selects — the agent pulls a turn's
//!    authoritative text with `goddard-agent read` when it needs it.
//!    Extraction, not summarization, is what keeps the handoff lossless
//!    enough to trust.
//! 3. The envelope rides the next outbound prompt as a one-shot prepend
//!    (`AgentSession::take_provider_context`), the same delivery a
//!    worktree-move notice uses, so every provider receives it identically.
//!
//! A suspended provider's own conversation stays resumable: the switch
//! records its cursor and boundary so switching back later resumes it and
//! injects only the work it missed. When that cursor no longer resolves —
//! the provider-side session was deleted or expired — the switch falls back
//! to a fresh session seeded with the full extract, and the transcript
//! marker notes the restart.
//!
//! Degradation, in order: a daemon that cannot place `goddard-agent` on the
//! session's PATH (a remote host provisioned with the daemon alone) keeps
//! the verbatim push — the index would point at a tool the agent does not
//! have. A small segment skips the eval call and pushes verbatim anyway. A
//! missing eval backend or an answer set too thin to trust degrades the
//! index to a pointer-only handoff — the switch still proceeds.
//!
//! The eval call and the resumability probe run on the session's daemon via
//! `Command::Evaluate` / `Command::LoadProviderSession`, off the UI thread.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;
use waku_protocol::eval::{EvalAnswer, EvalQuestion, Evaluation};
use waku_protocol::model::{
    ActivityItem, AgentSession, MessageRole, ProviderKind, SessionOptions, TranscriptBoundary,
    truncate_chars,
};
use waku_protocol::{Command, PromptConfiguration, ProviderSwitchRequest, ResponsePayload};

use super::*;

/// Decision-log `feature` for the compaction call.
const SWITCH_EVAL_FEATURE: &str = "provider-switch";
/// Compaction asks one question per transcript item over a large state — far
/// past the 5s budget latency-bound callers get. Still bounded: a wedged
/// backend must not hang the session forever.
const SWITCH_EVAL_TIMEOUT_SECS: u64 = 180;
/// A `Noul` probability at or above this keeps the item verbatim.
const KEEP_THRESHOLD: f64 = 0.5;
/// Per-item text cap so one giant tool output cannot dominate the state.
const ITEM_TEXT_CAP: usize = 2_000;
/// One index span's cap — a sentence or an activity line clipped to a few
/// lines of text.
const SPAN_TEXT_CAP: usize = 320;
/// The index lists at most this many scored spans under one turn — it is a
/// map of what to retrieve, not the transcript itself.
const INDEX_SPANS_PER_TURN: usize = 6;
/// Below this size a fresh-start segment is cheaper to push verbatim than
/// to index — and the eval call is skipped entirely.
const PUSH_FLOOR_BYTES: usize = 16 * 1024;
/// The compact state-and-questions payload must stay under this; the oldest
/// scored items drop first (always-kept user text never does).
const MAX_EVAL_PAYLOAD_BYTES: usize = 256 * 1024;
#[cfg(test)]
const MAX_STATE_BYTES: usize = MAX_EVAL_PAYLOAD_BYTES;
/// Fewer answered questions than this fraction of those asked means the
/// backend's response cannot be trusted to select anything.
const MIN_ANSWERED_FRACTION: f64 = 0.5;

/// One transcript line offered to the evaluation model, carrying its
/// absolute position so segment membership survives list order.
struct ContextItem {
    /// Question key and envelope identity: `m12` for a message, `b4.1` for a
    /// block's activity.
    id: String,
    position: ItemPosition,
    /// User-authored text is always carried verbatim, never scored.
    always: bool,
    /// The 1-based turn the item belongs to — `goddard-agent read --turn`
    /// selects by this number. Unturned content (markers, legacy
    /// rows) groups under `None`.
    turn: Option<usize>,
    text: String,
}

#[derive(Clone, Copy)]
enum ItemPosition {
    Message(usize),
    Block(usize),
}

impl ContextItem {
    /// Whether the item sits at or past `boundary` — the segment a suspended
    /// provider has never seen. Positions are append-order indexes, so a
    /// rewind that shortened the transcript simply matches fewer.
    fn in_segment(&self, boundary: TranscriptBoundary) -> bool {
        match self.position {
            ItemPosition::Message(index) => index >= boundary.messages,
            ItemPosition::Block(index) => index >= boundary.blocks,
        }
    }
}

/// The rendered text of one activity for the envelope — title plus the
/// bounded detail fields, clipped so a megabyte of tool output becomes a
/// page.
fn activity_text(activity: &ActivityItem) -> Option<String> {
    activity.condensed_text(ITEM_TEXT_CAP)
}

/// Flatten the transcript into scoreable items in reading order: blocks
/// render after `after_message` messages, so a block precedes the message at
/// that index. Hidden provider-facing nudges are not context. Each item
/// carries its 1-based turn so the index can point at
/// `goddard-agent read --turn N`; unturned content (markers, legacy
/// rows) belongs to the turn it follows.
fn context_items(session: &AgentSession) -> Vec<ContextItem> {
    let turn_numbers: std::collections::HashMap<Uuid, usize> = session
        .turns
        .iter()
        .map(|entry| (entry.id, entry.turn_count))
        .collect();
    let turn_of = |turn_id: Option<Uuid>| turn_id.and_then(|id| turn_numbers.get(&id)).copied();
    let mut items = Vec::new();
    let mut last_turn = None;
    for position in 0..=session.messages.len() {
        for (block_index, block) in session.transcript_blocks.iter().enumerate() {
            if block.after_message != position {
                continue;
            }
            let block_turn = turn_of(block.turn_id).or(last_turn);
            for (activity_index, activity) in block.activities.iter().enumerate() {
                if crate::model::is_context_compaction(activity) {
                    continue;
                }
                if let Some(text) = activity_text(activity) {
                    items.push(ContextItem {
                        id: format!("b{block_index}.{activity_index}"),
                        position: ItemPosition::Block(block_index),
                        always: false,
                        turn: block_turn,
                        text,
                    });
                }
            }
        }
        let Some(message) = session.messages.get(position) else {
            continue;
        };
        let message_turn = turn_of(message.turn_id).or(last_turn);
        if message_turn.is_some() {
            last_turn = message_turn;
        }
        if message.hidden || message.visible_content().trim().is_empty() {
            continue;
        }
        let role = match message.role {
            MessageRole::User => "User",
            MessageRole::Assistant => "Assistant",
            MessageRole::System => "System",
        };
        items.push(ContextItem {
            id: format!("m{position}"),
            position: ItemPosition::Message(position),
            always: message.role == MessageRole::User,
            turn: message_turn,
            // Compaction replays what the provider saw — the atoms' pasted
            // text and session tokens, not the bubble's chip labels.
            text: format!(
                "{role}: {}",
                composer::atom_payload_content(message.visible_content(), &message.atoms).trim()
            ),
        });
    }
    items
}

/// One verbatim fragment an index entry may carry: a line or sentence of an
/// assistant message, or one line of a condensed activity. Spans are what
/// Jev selects — never generated text — and each inherits its parent item's
/// turn for grouping.
struct IndexSpan {
    /// Question key: the parent item's id plus its own index, `m12.3`.
    id: String,
    text: String,
}

/// Split one scored item's text into span candidates: line by line, with
/// long lines broken at sentence boundaries so a dense paragraph still
/// offers quotable pieces.
fn item_spans(item: &ContextItem) -> Vec<IndexSpan> {
    let mut spans = Vec::new();
    let mut push = |text: &str| {
        let text = text.trim();
        if !text.is_empty() {
            spans.push(IndexSpan {
                id: format!("{}.{}", item.id, spans.len()),
                text: truncate_chars(text, SPAN_TEXT_CAP),
            });
        }
    };
    for line in item.text.lines() {
        if line.trim().chars().count() <= SPAN_TEXT_CAP {
            push(line);
        } else {
            for piece in line.split_inclusive(['.', '!', '?']) {
                push(piece);
            }
        }
    }
    spans
}

/// The eval `state`/`questions` pair for provider-switch candidates — one
/// `Noul` per transcript item or index span.
fn eval_payload_fits(state: &Value, questions: &BTreeMap<String, EvalQuestion>) -> bool {
    let Ok(state) = serde_json::to_vec(state) else {
        return false;
    };
    let Ok(questions) = serde_json::to_vec(questions) else {
        return false;
    };
    let bytes = b"{\"state\":"
        .len()
        .saturating_add(state.len())
        .saturating_add(b",\"questions\":".len())
        .saturating_add(questions.len())
        .saturating_add(b"}".len());
    bytes <= MAX_EVAL_PAYLOAD_BYTES
}

fn span_eval_payload(spans: &[IndexSpan]) -> (Value, BTreeMap<String, EvalQuestion>) {
    let state = json!({
        "task": "session-context-index",
        "items": spans
            .iter()
            .map(|span| json!({ "id": span.id, "text": span.text }))
            .collect::<Vec<_>>(),
    });
    let questions = spans
        .iter()
        .map(|span| {
            (
                span.id.clone(),
                EvalQuestion::Noul {
                    instructions: "This span is from an agent coding session migrating to a \
                        different provider. The new agent starts fresh but can pull any turn's \
                        full transcript on demand. Answer true when the span is worth indexing \
                        as a pointer: a decision, requirement, file change and its path, an \
                        error and how it was resolved, a command's outcome, or a fact the new \
                        agent cannot re-derive from the repository. Answer false for \
                        acknowledgements, pleasantries, and superseded attempts."
                        .to_owned(),
                    criteria: None,
                },
            )
        })
        .collect();
    (state, questions)
}

fn span_eval(spans: &[IndexSpan]) -> (Value, BTreeMap<String, EvalQuestion>) {
    // Payload size decreases monotonically as older spans are removed, so a
    // binary search avoids rebuilding the full request once per dropped span.
    let mut low = 0;
    let mut high = spans.len();
    while low < high {
        let middle = low + (high - low) / 2;
        let (state, questions) = span_eval_payload(&spans[middle..]);
        if eval_payload_fits(&state, &questions) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    let payload = span_eval_payload(&spans[low..]);
    if eval_payload_fits(&payload.0, &payload.1) {
        payload
    } else {
        (json!({}), BTreeMap::new())
    }
}

/// The eval `state`/`questions` pair for one segment. When the serialized
/// items would exceed the payload cap, the oldest scored items drop out
/// first — user-authored text remains verbatim.
fn compaction_eval_payload(
    items: &[ContextItem],
    drop_oldest_scored: usize,
) -> (Value, BTreeMap<String, EvalQuestion>) {
    let mut dropped = 0usize;
    let kept: Vec<&ContextItem> = items
        .iter()
        .filter(|item| {
            if item.always {
                return true;
            }
            if dropped < drop_oldest_scored {
                dropped += 1;
                return false;
            }
            true
        })
        .collect();
    let state = json!({
        "task": "session-context-extraction",
        "items": kept
            .iter()
            .map(|item| json!({ "id": item.id, "text": item.text }))
            .collect::<Vec<_>>(),
    });
    let questions = kept
        .iter()
        .filter(|item| !item.always)
        .map(|item| {
            (
                item.id.clone(),
                EvalQuestion::Noul {
                    instructions: "This item is from an agent coding session being migrated to \
                        a different provider. Answer true when the new agent must see it \
                        verbatim to continue correctly: requirements and decisions, file edits \
                        and their paths, errors and how they were resolved, command outcomes, \
                        or facts that cannot be re-derived from the repository. Answer false \
                        for acknowledgements, pleasantries, and superseded attempts."
                        .to_owned(),
                    criteria: None,
                },
            )
        })
        .collect();
    (state, questions)
}

fn compaction_eval(items: &[ContextItem]) -> (Value, BTreeMap<String, EvalQuestion>) {
    let scored_count = items.iter().filter(|item| !item.always).count();
    let mut low = 0;
    let mut high = scored_count;
    while low < high {
        let middle = low + (high - low) / 2;
        let (state, questions) = compaction_eval_payload(items, middle);
        if eval_payload_fits(&state, &questions) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    let payload = compaction_eval_payload(items, low);
    if eval_payload_fits(&payload.0, &payload.1) {
        payload
    } else {
        (json!({}), BTreeMap::new())
    }
}

/// A `Noul` response that answered so few questions its selections cannot be
/// trusted — the handoff degrades rather than shipping an arbitrary subset.
fn answers_too_thin(asked: usize, evaluation: &Evaluation) -> bool {
    asked > 0 && (evaluation.answers.len() as f64) < asked as f64 * MIN_ANSWERED_FRACTION
}

/// The verbatim push envelope: every always-kept item plus each scored item
/// Jev kept, in transcript order. `evaluation: None` pushes the segment
/// unfiltered — the degradation path when nothing could score it.
fn assemble_push_envelope(
    segment: &[ContextItem],
    resumed: bool,
    from: ProviderKind,
    evaluation: Option<&Evaluation>,
) -> String {
    let kept: Vec<&str> = segment
        .iter()
        .filter(|item| {
            item.always
                || match evaluation.and_then(|evaluation| evaluation.answers.get(&item.id)) {
                    Some(EvalAnswer::Noul { noul }) => *noul >= KEEP_THRESHOLD,
                    // An unanswered or mistyped item errs toward retention.
                    _ => true,
                }
        })
        .map(|item| item.text.as_str())
        .collect();
    let intro = if resumed {
        format!(
            "This task ran on {} while you were away. The work it did in the meantime \
             follows verbatim; your own earlier context is still intact. Treat it as \
             established history and continue the task.",
            from.display_name()
        )
    } else {
        format!(
            "This task was migrated to you from {}. The earlier conversation is not in \
             your context — the essentials, extracted verbatim from its transcript, \
             follow. Treat them as established history and continue the task from its \
             current state.",
            from.display_name()
        )
    };
    let kind = if resumed { "delta" } else { "full" };
    format!(
        "{intro}\n\n<goddard-session-context source=\"{}\" kind=\"{kind}\">\n{}\n</goddard-session-context>",
        from.id(),
        kept.join("\n\n")
    )
}

/// Turn-grouped index lines for one segment: `lines_of` yields each item's
/// `(line, scored)` pairs — scored lines cap at [`INDEX_SPANS_PER_TURN`]
/// per turn, always-kept user text never does. Returns the rendered body
/// plus the `turns="low-high"` attribute for the envelope tag — the same
/// deterministic render the daemon stores as the session's transcript-index
/// chunk, so the pushed envelope and the canonical index cannot drift.
fn index_body(
    segment: &[ContextItem],
    lines_of: impl Fn(&ContextItem) -> Vec<(String, bool)>,
) -> (String, String) {
    let mut groups: Vec<(Option<usize>, Vec<String>, usize)> = Vec::new();
    let group = |groups: &mut Vec<(Option<usize>, Vec<String>, usize)>, turn: Option<usize>| {
        groups
            .iter()
            .position(|(group_turn, ..)| *group_turn == turn)
            .unwrap_or_else(|| {
                groups.push((turn, Vec::new(), 0));
                groups.len() - 1
            })
    };
    for item in segment {
        for (line, scored_line) in lines_of(item) {
            let index = group(&mut groups, item.turn);
            let (.., lines, scored) = &mut groups[index];
            if !scored_line || *scored < INDEX_SPANS_PER_TURN {
                *scored += usize::from(scored_line);
                lines.push(line);
            }
        }
    }
    let groups: Vec<(Option<usize>, Vec<String>)> = groups
        .into_iter()
        .map(|(turn, lines, ..)| (turn, lines))
        .collect();
    waku_protocol::model::render_transcript_index(&groups)
}

/// The pull-model handoff: the user's own messages verbatim plus a per-turn
/// index of the spans Jev kept, and the exact `goddard-agent read`
/// invocations that pull a turn's authoritative text. `evaluation: None`
/// produces the pointer-only degradation — the same skeleton with no scored
/// spans.
fn assemble_index_envelope(
    segment: &[ContextItem],
    resumed: bool,
    from: ProviderKind,
    evaluation: Option<&Evaluation>,
) -> String {
    let (body, range) = index_body(segment, |item| {
        if item.always {
            return vec![(item.text.clone(), false)];
        }
        let Some(evaluation) = evaluation else {
            return Vec::new();
        };
        item_spans(item)
            .into_iter()
            .filter(|span| {
                matches!(
                    evaluation.answers.get(&span.id),
                    Some(EvalAnswer::Noul { noul }) if *noul >= KEEP_THRESHOLD
                )
            })
            .map(|span| (format!("— {}", span.text), true))
            .collect()
    });
    let intro = if resumed {
        format!(
            "This task ran on {} while you were away. The turns it added are indexed \
             below — read their full text with `goddard-agent read --turn N` \
             before relying on details; your own earlier context is still intact.",
            from.display_name()
        )
    } else {
        format!(
            "This task was migrated to you from {}. Its earlier conversation is not in \
             your context — Goddard keeps it. `goddard-agent read` returns the \
             transcript listing; `goddard-agent read --turn N` returns one \
             turn's full messages and tool output. Below are the user's own words \
             verbatim and an index of verbatim excerpts by turn — read a turn before \
             relying on its details.",
            from.display_name()
        )
    };
    format!(
        "{intro}\n\n<goddard-session-context source=\"{}\" kind=\"index\"{range}>\n{}</goddard-session-context>",
        from.id(),
        body
    )
}

/// A picker pick routed through the switch flow: explicit model when the row
/// named one, else `None` and the switch resolves the provider's MRU.
pub(super) struct ProviderSwitchPick {
    pub provider: ProviderKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: bool,
}

/// Estimate shown in the confirm dialog: how many turns the handoff covers,
/// counting only the segment the target has never seen.
pub(super) fn provider_switch_estimate(session: &AgentSession, target: ProviderKind) -> usize {
    let boundary = session
        .suspended_provider_sessions
        .iter()
        .find(|entry| entry.provider == target)
        .map(|entry| entry.boundary)
        .unwrap_or_default();
    let items = context_items(session);
    let mut turns = items
        .iter()
        .filter(|item| item.in_segment(boundary))
        .filter_map(|item| item.turn)
        .collect::<std::collections::BTreeSet<_>>();
    // Unturned items (markers, legacy rows) count as one group.
    if items
        .iter()
        .any(|item| item.in_segment(boundary) && item.turn.is_none())
    {
        turns.insert(usize::MAX);
    }
    turns.len()
}

impl Waku {
    /// The newest sibling session's model on `provider` — the MRU a switch
    /// lands on when the pick named no model. Traits then come from the
    /// per-model memory like any other pick.
    fn mru_model_for(&self, provider: ProviderKind) -> Option<String> {
        self.state
            .sessions
            .iter()
            .filter(|session| session.provider == provider && updates_new_task_defaults(session))
            .filter_map(|session| session.model.as_deref().map(|m| (m, session.updated_at)))
            .max_by_key(|(_, updated_at)| *updated_at)
            .map(|(model, _)| model.to_owned())
    }

    /// Confirm the dialog: snapshot what the background work needs, then run
    /// the resumability probe and the compaction eval off the UI thread.
    /// Failure aborts — the session stays on its current provider.
    pub(super) fn confirm_provider_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.provider_switch_dialog.take() else {
            return;
        };
        let session_id = dialog.session_id;
        let target = dialog.pick.provider;
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            self.refocus_composer(window, cx);
            return;
        };
        // The dialog sat open; the session may have moved since.
        if session.is_busy()
            || session.provider == target
            || !session.detail_loaded
            || self.provider_switch_in_flight.contains(&session_id)
        {
            self.refocus_composer(window, cx);
            return;
        }
        let Some(daemon) = self.daemon_for_session(session_id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            self.refocus_composer(window, cx);
            return;
        };
        // Neither the eval backend nor the read surface is required to
        // switch: a missing backend degrades the index to a pointer, and a
        // daemon without `goddard-agent` falls back to the verbatim push.
        let eval_available = daemon.settings().eval_ready();
        let client = daemon.client();
        let cli_available = client.agent_cli_available();
        let from = session.provider;
        let outgoing_runtime = self
            .runtimes
            .get(&session_id)
            .and_then(|runtime| runtime.driver.daemon_runtime_id());
        let cwd = self
            .workspace_path_for_session(session)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let pick = dialog.pick;
        let (model, reasoning_effort, service_tier, context_window) = match pick.model {
            Some(model) => {
                let (_, _, window) = self.state.model_traits_for(target, &model);
                (
                    Some(model),
                    pick.effort,
                    pick.fast.then(|| "fast".to_owned()),
                    window,
                )
            }
            None if session.boss_managed => (None, None, None, None),
            None => match self.mru_model_for(target) {
                Some(model) => {
                    let (effort, tier, window) = self.state.model_traits_for(target, &model);
                    (Some(model), effort, tier, window)
                }
                None => (None, None, None, None),
            },
        };
        let configuration = PromptConfiguration {
            provider: target,
            options: SessionOptions {
                mode: session.runtime_mode,
                model,
                reasoning_effort,
                service_tier,
                context_window,
            },
        };
        self.provider_switch_in_flight.insert(session_id);
        self.show_toast(tr!(
            "provider_switch.working",
            provider = target.display_name()
        ));
        cx.notify();
        cx.spawn(async move |waku, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    // A visible transcript may be a slice with no resume state.
                    // Prepare from the daemon's complete, detached snapshot.
                    let ResponsePayload::Session {
                        session: Some(source),
                    } = client.request(
                        session_id,
                        Uuid::nil(),
                        Command::HydrateSession { session_id },
                    )?
                    else {
                        anyhow::bail!("the task is unavailable");
                    };
                    anyhow::ensure!(
                        source.provider == from && !source.is_busy(),
                        "the task changed while the provider handoff was prepared"
                    );
                    let suspended = source.suspended_provider_sessions.iter().find(|entry| {
                        entry.provider == target && entry.cursor.provider() == target
                    });
                    let resume = suspended.filter(|entry| {
                        matches!(
                            client.request(
                                Uuid::nil(),
                                Uuid::nil(),
                                Command::LoadProviderSession {
                                    cursor: entry.cursor.clone(),
                                    cwd,
                                    updated_at: None,
                                },
                            ),
                            Ok(ResponsePayload::ProviderSessionHistory { .. }),
                        )
                    });
                    let resumed = resume.is_some();
                    let boundary = resume.map(|entry| entry.boundary).unwrap_or_default();
                    let segment: Vec<ContextItem> = context_items(&source)
                        .into_iter()
                        .filter(|item| item.in_segment(boundary))
                        .collect();
                    let small = segment.iter().map(|item| item.text.len()).sum::<usize>()
                        <= PUSH_FLOOR_BYTES;
                    // Which handoff the segment gets:
                    // - no `goddard-agent` on the daemon's host: verbatim push,
                    //   filtered when the eval ran — the index would point at
                    //   a tool the agent does not have;
                    // - resumed: the verbatim delta, same as always;
                    // - fresh + small: the verbatim push, no eval needed;
                    // - fresh + large: the index of Jev-selected spans.
                    let use_index = !resumed && cli_available && !small;
                    let should_evaluate = eval_available && (resumed || !small);
                    let (state, questions) = if !should_evaluate {
                        (json!({}), BTreeMap::new())
                    } else if use_index {
                        let spans: Vec<IndexSpan> = segment
                            .iter()
                            .filter(|item| !item.always)
                            .flat_map(item_spans)
                            .collect();
                        span_eval(&spans)
                    } else {
                        compaction_eval(&segment)
                    };
                    // The daemon inserts the session's transcript index
                    // into the memory engine — the same render the envelope
                    // carries — so this switch and every later handoff read
                    // one canonical record. Failure only skips the durable
                    // copy; the envelope still goes out.
                    let _ =
                        client.request(session_id, Uuid::nil(), waku_client::Command::IndexSession);
                    let asked = questions.len();
                    let evaluate =
                        should_evaluate && asked > 0 && eval_payload_fits(&state, &questions);
                    // An eval failure — no backend, a transport error, an
                    // unparseable reply — degrades to the pointer/unfiltered
                    // handoff rather than aborting the switch.
                    let evaluation = if evaluate {
                        client
                            .request(
                                Uuid::nil(),
                                session_id,
                                waku_client::Command::Evaluate {
                                    state,
                                    questions,
                                    feature: Some(SWITCH_EVAL_FEATURE.to_owned()),
                                    timeout_secs: Some(SWITCH_EVAL_TIMEOUT_SECS),
                                },
                            )
                            .ok()
                            .and_then(|payload| match payload {
                                waku_client::ResponsePayload::Evaluation { evaluation } => {
                                    Some(evaluation)
                                }
                                _ => None,
                            })
                    } else {
                        None
                    };
                    // An answer set too thin to trust counts as no answers —
                    // pointer-only when the agent can read, unfiltered push
                    // when it cannot.
                    let evaluation = evaluation.filter(|eval| !answers_too_thin(asked, eval));
                    let envelope = if !cli_available {
                        assemble_push_envelope(&segment, resumed, from, evaluation.as_ref())
                    } else if resumed {
                        match evaluation {
                            Some(evaluation) => {
                                assemble_push_envelope(&segment, true, from, Some(&evaluation))
                            }
                            // Nothing usable scored the delta — the resumed
                            // agent reads it back itself.
                            None => assemble_index_envelope(&segment, true, from, None),
                        }
                    } else if small {
                        assemble_push_envelope(&segment, false, from, None)
                    } else {
                        assemble_index_envelope(&segment, false, from, evaluation.as_ref())
                    };
                    let request = ProviderSwitchRequest {
                        source: from,
                        history_generation: source.history_generation,
                        boundary: source.transcript_boundary(),
                        configuration,
                        resume_cursor: resume.map(|entry| entry.cursor.clone()),
                        handoff: envelope,
                    };
                    match client.request(
                        session_id,
                        Uuid::nil(),
                        Command::SwitchSessionProvider { request },
                    )? {
                        ResponsePayload::Session {
                            session: Some(session),
                        } => Ok(session),
                        _ => {
                            anyhow::bail!("the daemon returned an invalid provider switch response")
                        }
                    }
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_provider_switch(session_id, outgoing_runtime, outcome, cx);
            });
        })
        .detach();
    }

    fn finish_provider_switch(
        &mut self,
        session_id: Uuid,
        outgoing_runtime: Option<Uuid>,
        outcome: anyhow::Result<AgentSession>,
        cx: &mut Context<Self>,
    ) {
        self.provider_switch_in_flight.remove(&session_id);
        let switched = match outcome {
            Ok(session) => session,
            Err(error) => {
                self.show_toast(tr!("provider_switch.failed", error = format!("{error:#}")));
                cx.notify();
                return;
            }
        };
        let Some(session) = self.state.session_mut(session_id) else {
            return;
        };
        if session.metadata_revision > switched.metadata_revision
            || session.history_generation != switched.history_generation
            || session.is_busy()
        {
            self.stale_task_details.insert(session_id);
            self.defer_queue_drain(session_id);
            self.ensure_session_loaded(session_id, cx);
            return;
        }
        waku_protocol::task_metadata::TaskMetadataEdit::capture(
            waku_protocol::task_metadata::TaskMetadataField::Configuration,
            &switched,
        )
        .apply(session);
        session.metadata_revision = switched.metadata_revision;
        session.title = switched.title;
        session.auto_title = switched.auto_title;
        session.auto_title_is_prompt = switched.auto_title_is_prompt;
        session.provider_cursor = switched.provider_cursor;
        session.antigravity_acp = switched.antigravity_acp;
        session.suspended_provider_sessions = switched.suspended_provider_sessions;
        session.pending_provider_context = switched.pending_provider_context;
        session.provider_session_id = None;
        session.pending_model_switch = None;
        session.agent_preset = None;
        session.available_commands.clear();
        session.context_usage = None;
        session.runtime_event_cursor = None;
        session.updated_at = session.updated_at.max(switched.updated_at);
        for message in &mut session.queued_messages {
            if !message.is_agent_owned() {
                message.configuration = None;
            }
        }
        for marker in switched.messages {
            if !session
                .messages
                .iter()
                .any(|message| message.id == marker.id)
            {
                session.messages.push(marker);
            }
        }
        let provider = session.provider;
        // The daemon retired the old runtime before acknowledging the switch.
        if let Some(outgoing_runtime) = outgoing_runtime
            && self
                .runtimes
                .get(&session_id)
                .is_some_and(|runtime| runtime.driver.daemon_runtime_id() == Some(outgoing_runtime))
        {
            self.runtimes.remove(&session_id);
            self.mark_background_work_lost(session_id);
            self.project_switch_reset_pending.remove(&session_id);
            self.cancel_drains.remove(&session_id);
        }
        self.refresh_composer_sources(cx);
        // A switch is a model choice too — mirror the resolved combo into
        // the last-used defaults like `choose_model` does.
        if let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id && updates_new_task_defaults(session))
            && let Some(model) = session.model.clone()
        {
            self.state.last_provider = provider;
            self.state.last_auto_route = false;
            self.state.last_model = Some(model);
            self.state
                .last_reasoning_effort
                .clone_from(&session.reasoning_effort);
            self.state
                .last_service_tier
                .clone_from(&session.service_tier);
            self.state
                .last_context_window
                .clone_from(&session.context_window);
        }
        self.save();
        cx.notify();
        let focus = self.composer_focus(cx);
        let window_handle = self.window_handle;
        let _ = window_handle.update(cx, |_, window, cx| window.focus(&focus, cx));
        // A prompt submitted mid-switch queued as a follow-up; it belongs to
        // the new provider now.
        self.drain_queued_message(session_id, cx);
    }

    /// Close any switch dialog and put the composer back in focus.
    pub(super) fn refocus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::eval::EvalAnswer;

    fn session_with_history() -> AgentSession {
        let project = waku_protocol::model::Project::from_path(std::path::PathBuf::from("/tmp/p"));
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.push_message(MessageRole::User, "fix the build");
        session.push_message(MessageRole::Assistant, "done");
        session
            .transcript_blocks
            .push(waku_protocol::model::TranscriptBlock {
                after_message: 2,
                turn_id: None,
                activities: vec![ActivityItem::new(
                    None,
                    waku_protocol::model::ActivityKind::Command,
                    "Ran cargo build",
                    Some("ok".to_owned()),
                    true,
                )],
            });
        session
    }

    fn evaluation(pairs: &[(&str, f64)]) -> Evaluation {
        Evaluation {
            model: "jev-test".to_owned(),
            answers: pairs
                .iter()
                .map(|(id, noul)| ((*id).to_owned(), EvalAnswer::Noul { noul: *noul }))
                .collect(),
            usage: Default::default(),
            latency_ms: 0,
            provider_metadata: None,
        }
    }

    #[test]
    fn items_carry_absolute_positions() {
        let session = session_with_history();
        let items = context_items(&session);
        assert_eq!(items.len(), 3);
        assert!(items[0].always);
        assert_eq!(items[0].id, "m0");
        // The block anchored after message 2 renders after both messages.
        assert_eq!(items[2].id, "b0.0");
    }

    #[test]
    fn delta_segment_keeps_only_post_boundary_items() {
        let session = session_with_history();
        let items = context_items(&session);
        let boundary = TranscriptBoundary {
            messages: 1,
            blocks: 0,
        };
        let segment: Vec<_> = items
            .iter()
            .filter(|item| item.in_segment(boundary))
            .collect();
        assert_eq!(segment.len(), 2);
        assert_eq!(segment[0].id, "m1");
    }

    #[test]
    fn push_envelope_keeps_user_text_and_selected_items_verbatim() {
        let session = session_with_history();
        let items = context_items(&session);
        let evaluation = evaluation(&[("m1", 0.9), ("b0.0", 0.1)]);
        let envelope =
            assemble_push_envelope(&items, false, ProviderKind::Claude, Some(&evaluation));
        assert!(envelope.contains("User: fix the build"));
        assert!(envelope.contains("Assistant: done"));
        assert!(!envelope.contains("Ran cargo build"));
        assert!(envelope.contains("kind=\"full\""));

        // No evaluation pushes the segment unfiltered.
        let envelope = assemble_push_envelope(&items, false, ProviderKind::Claude, None);
        assert!(envelope.contains("Ran cargo build"));
    }

    #[test]
    fn a_thin_answer_set_is_detected_not_fatal() {
        let session = session_with_history();
        let items = context_items(&session);
        let asked = items.iter().filter(|item| !item.always).count();
        assert!(answers_too_thin(asked, &evaluation(&[])));
        assert!(!answers_too_thin(
            asked,
            &evaluation(&[("m1", 0.9), ("b0.0", 0.2)])
        ));
    }

    #[test]
    fn the_index_envelope_groups_verbatim_spans_by_turn() {
        let project = waku_protocol::model::Project::from_path(std::path::PathBuf::from("/tmp/p"));
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.begin_turn("fix the build");
        // One long line — the sentence splitter offers its pieces as
        // separate spans.
        session.push_message(
            MessageRole::Assistant,
            format!(
                "The lock ordering inverts in sync(). {}",
                "noise ".repeat(80)
            ),
        );
        session.finish_active_turn(waku_protocol::model::TurnStatus::Completed);
        session.begin_turn("and the tests?");
        session.push_message(MessageRole::Assistant, "All green now.");
        session.finish_active_turn(waku_protocol::model::TurnStatus::Completed);

        let items = context_items(&session);
        // Turn one keeps its first assistant sentence; the filler tail and
        // turn two's reply drop.
        let evaluation = evaluation(&[("m1.0", 0.9), ("m1.1", 0.1), ("m3.0", 0.1)]);
        let envelope =
            assemble_index_envelope(&items, false, ProviderKind::Claude, Some(&evaluation));

        assert!(envelope.contains("kind=\"index\""));
        assert!(envelope.contains("turns=\"1-2\""));
        assert!(envelope.contains("turn 1\n  User: fix the build"));
        assert!(envelope.contains("turn 2\n  User: and the tests?"));
        assert!(envelope.contains("The lock ordering inverts in sync()."));
        assert!(!envelope.contains("noise"));
        assert!(!envelope.contains("All green"));
        // The pull contract is named exactly.
        assert!(envelope.contains("goddard-agent read --turn N"));

        // No evaluation is the pointer-only degradation: user text and the
        // turn map remain, nothing else is claimed.
        let envelope = assemble_index_envelope(&items, false, ProviderKind::Claude, None);
        assert!(envelope.contains("kind=\"index\""));
        assert!(envelope.contains("User: fix the build"));
        assert!(!envelope.contains("lock ordering"));
    }

    #[test]
    fn a_span_kept_past_the_turn_cap_still_names_its_turn() {
        let project = waku_protocol::model::Project::from_path(std::path::PathBuf::from("/tmp/p"));
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.begin_turn("go");
        session.push_message(
            MessageRole::Assistant,
            (0..10)
                .map(|index| format!("detail {index}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        session.finish_active_turn(waku_protocol::model::TurnStatus::Completed);

        let items = context_items(&session);
        // Every span kept — the per-turn cap bounds what the index lists.
        let pairs: Vec<(String, f64)> = (0..10).map(|index| (format!("m1.{index}"), 0.9)).collect();
        let evaluation = evaluation(
            &pairs
                .iter()
                .map(|(id, noul)| (id.as_str(), *noul))
                .collect::<Vec<_>>(),
        );
        let envelope =
            assemble_index_envelope(&items, false, ProviderKind::Claude, Some(&evaluation));
        let kept = (0..10)
            .filter(|index| envelope.contains(&format!("detail {index}")))
            .count();
        assert_eq!(kept, INDEX_SPANS_PER_TURN);
        assert!(envelope.contains("turn 1\n"));
    }

    #[test]
    fn oversized_state_drops_oldest_scored_items_first() {
        let project = waku_protocol::model::Project::from_path(std::path::PathBuf::from("/tmp/p"));
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.push_message(MessageRole::User, "task");
        for _ in 0..300 {
            session.push_message(MessageRole::Assistant, "x".repeat(2000));
        }
        let items = context_items(&session);
        let (state, questions) = compaction_eval(&items);
        let serialized = serde_json::to_string(&state).unwrap();
        assert!(serialized.len() <= MAX_STATE_BYTES + 1024);
        // The newest scored items and the user message survive; the oldest
        // scored items are what drop.
        assert!(questions.contains_key("m300"));
        assert!(!questions.contains_key("m1"));
        assert!(serialized.contains("User: task"));
    }
}
