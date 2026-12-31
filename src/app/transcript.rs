use super::*;
use waku_client::persistence::ToolCallVisibility;
use waku_protocol::boss_chat::{Appearance, EventContent, Prompt, Request, RequestNotice, Routing};

#[derive(Default)]
pub(super) struct BossChatRowPositions {
    pub(super) appearances: HashMap<Uuid, usize>,
    groups: HashMap<Uuid, usize>,
    divider: Option<usize>,
    pub(super) hidden_request_cards: HashSet<Uuid>,
    pub(super) outcome_sources: HashMap<Uuid, Uuid>,
}

// Boss Chat has one ordering authority, including partial pages and quotes.
fn project_boss_chat_rows(
    appearances: &[Appearance],
    represented: &HashMap<Uuid, TranscriptRowKind>,
) -> Vec<TranscriptRowKind> {
    appearances.iter().filter_map(|appearance| {
        if appearance.repeated_context {
            represented.contains_key(&appearance.group_id)
                .then_some(TranscriptRowKind::BossChatContext(appearance.id))
        } else {
            represented.get(&appearance.id).copied()
        }
    }).collect()
}

#[cfg(test)]
#[test]
fn boss_chat_projection_keeps_partial_pages_and_repeated_context_in_stored_order() {
    let id = Uuid::from_u128;
    let original = |n| Appearance {
        id: id(n),
        event_id: id(n),
        group_id: id(n),
        repeated_context: false,
        priority_after: None,
        priority_before: None,
    };
    let quote = Appearance {
        event_id: id(1),
        group_id: id(3),
        repeated_context: true,
        priority_after: Some(id(2)),
        ..original(4)
    };
    let unloaded_quote = Appearance {
        id: id(8),
        group_id: id(6),
        ..quote.clone()
    };
    let appearances = [
        original(1),
        original(2),
        quote,
        original(5),
        original(3),
        unloaded_quote,
        original(6),
        original(7),
    ];
    let row = TranscriptRowKind::Message;
    let quote_row = TranscriptRowKind::BossChatContext(id(4));
    let answer = TranscriptRowKind::BossChatContext(id(3));
    let file = TranscriptRowKind::BossChatDeliverable(id(7));
    let full = HashMap::from([
        (id(1), row(1)),
        (id(2), row(2)),
        (id(3), answer),
        (id(5), row(5)),
        (id(7), file),
    ]);
    assert_eq!(
        project_boss_chat_rows(&appearances, &full),
        [row(1), row(2), quote_row, row(5), answer, file],
    );
    let mut partial = full;
    partial.remove(&id(1));
    partial.remove(&id(2));
    assert_eq!(
        project_boss_chat_rows(&appearances, &partial),
        [quote_row, row(5), answer, file],
    );
}

pub(super) const BOSS_DIVIDER_HEIGHT: f32 = 24.0;
const BOSS_DIVIDER_GAP: f32 = (BOSS_CHAT_MESSAGE_GAP - BOSS_DIVIDER_HEIGHT) / 2.0;
pub(super) const BOSS_EVENT_GROUP: &str = "boss-chat-event";
pub(super) const BOSS_CHAT_GROUP_GAP: f32 = 8.0;
const BOSS_CHAT_ITEM_GROUP_GAP: f32 = 24.0;
const BOSS_CHAT_MESSAGE_GAP: f32 = 48.0;
const BOSS_CHAT_COLLAPSED_GAP: f32 = 12.0;
// GPUI otherwise treats unseen messages as zero-height during pixel seeks.
// Use the transcript history estimate until layout supplies the real height.
const BOSS_CHAT_ESTIMATED_HEIGHT: Pixels = px(96.0);

pub(super) fn display_message_content(message: &Message) -> String {
    message.visible_content().to_owned()
}

/// Preparation owns the label until dispatch, then only provider evidence
/// changes sending to working. A connection alone does not accept a prompt.
pub(super) fn working_indicator_label(
    session: Option<&AgentSession>,
    stage: Option<SubmissionStage>,
    now: u64,
) -> String {
    if session.is_some_and(|session| session.status == SessionStatus::Background) {
        return tr!("transcript.waiting_background");
    }
    if session.is_some_and(|session| {
        session.compaction_hint(Instant::now())
            == Some(waku_protocol::compaction::CompactionHint::Possible)
    }) {
        return tr!("transcript.possible_compaction");
    }
    let turn = session.and_then(|session| session.turns.last());
    if turn.is_some_and(|turn| !turn.provider_turn_started) {
        return match stage {
            Some(SubmissionStage::Workspace) => tr!("routing.workspace"),
            Some(SubmissionStage::Checkpoint) => tr!("routing.checkpoint"),
            Some(SubmissionStage::Routing) => tr!("routing.in_progress"),
            Some(SubmissionStage::Starting) => tr!("composer.starting_agent"),
            None => tr!("transcript.sending_prompt"),
        };
    }
    let elapsed = turn
        .map(|turn| {
            let end = turn.completed_at.unwrap_or(now);
            end.saturating_sub(turn.provider_started_at.unwrap_or(turn.started_at))
        })
        .unwrap_or(0);
    tr!(
        "transcript.working_for",
        duration = format_working_elapsed(elapsed)
    )
}

pub(super) fn request_notice_kind(
    prompt: &Prompt,
    request: Option<&Request>,
    saved: Option<RequestNotice>,
) -> Option<RequestNotice> {
    if !matches!(prompt.routing, Routing::Classified { .. } | Routing::Routed { .. }) {
        return None;
    }
    saved.or_else(|| {
        let request = request?;
        Some(if prompt.id == request.id {
            RequestNotice::Started
        } else if request.resumed_prompts.contains(&prompt.id) {
            RequestNotice::Resumed
        } else {
            RequestNotice::Updated
        })
    })
}

/// Classification alone does not admit a decision to the coordinator.
pub(super) fn proposal_approval_receipt(
    prompt: &Prompt,
    request: Option<&Request>,
) -> Option<waku_protocol::boss_chat::CoordinatorTurn> {
    use waku_protocol::boss_chat::Intent;
    let request = request?;
    match prompt.routing {
        Routing::Classified { request_id, intent: Intent::Decision }
        | Routing::Routed { request_id } if request_id == request.id => {
            request.coordinator_turn(prompt.id)
        }
        _ => None,
    }
}

fn approved_proposal(prompt: &Prompt, request: Option<&Request>) -> Option<Uuid> {
    use waku_protocol::boss_chat::CoordinatorTurn;

    prompt.reply_to.filter(|_| {
        proposal_approval_receipt(prompt, request) == Some(CoordinatorTurn::Settled(true))
    })
}

pub(super) fn is_admitted_proposal_approval(prompt: &Prompt, request: Option<&Request>) -> bool {
    prompt.text == waku_protocol::boss_chat::APPROVE_PROPOSAL
        && prompt.reply_to.is_some()
        && proposal_approval_receipt(prompt, request).is_some()
}

#[test]
fn proposal_approval_uses_the_persisted_coordinator_receipt() {
    use waku_protocol::boss_chat::{APPROVE_PROPOSAL, CoordinatorTurn, Intent};

    let id = Uuid::from_u128(1);
    let request_id = Uuid::from_u128(2);
    let mut request: Request = serde_json::from_value(serde_json::json!({
        "id": request_id,
        "version": 0,
        "status": "active",
        "bossSessions": [],
        "coordinatorTurns": {},
        "resumedPrompts": [],
        "delegatedPrompts": [],
        "planningSessions": [],
        "currentEmployeesFrom": 0,
        "employees": [],
    })).unwrap();
    let mut prompt = Prompt {
        id,
        text: APPROVE_PROPOSAL.into(),
        submitted_at: 0,
        project_id: None,
        reply_to: Some(Uuid::from_u128(3)),
        reply_appearance: Some(Uuid::from_u128(3)),
        reply_excerpt: None,
        routing: Routing::Classified { request_id, intent: Intent::Decision },
    };
    assert_eq!(proposal_approval_receipt(&prompt, Some(&request)), None);
    assert_eq!(approved_proposal(&prompt, Some(&request)), None);
    assert!(!is_admitted_proposal_approval(&prompt, Some(&request)));
    for receipt in [
        CoordinatorTurn::Pending,
        CoordinatorTurn::Settled(true),
        CoordinatorTurn::Settled(false),
        CoordinatorTurn::Unconfirmed,
    ] {
        request.set_coordinator_turn(id, receipt);
        let reopened = serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert_eq!(proposal_approval_receipt(&prompt, Some(&reopened)), Some(receipt));
        assert!(is_admitted_proposal_approval(&prompt, Some(&reopened)));
        let mut follow_up = prompt.clone();
        follow_up.text = "Please continue.".into();
        assert!(!is_admitted_proposal_approval(&follow_up, Some(&reopened)));
        assert_eq!(
            approved_proposal(&prompt, Some(&reopened)),
            (receipt == CoordinatorTurn::Settled(true)).then_some(Uuid::from_u128(3)),
        );
    }
    for routing in [
        Routing::Pending,
        Routing::Retry { message: "Unavailable".into() },
        Routing::Clarify { message: "Cancelled".into() },
    ] {
        prompt.routing = routing;
        assert_eq!(proposal_approval_receipt(&prompt, Some(&request)), None);
        assert_eq!(approved_proposal(&prompt, Some(&request)), None);
    }
}

fn superseded_boss_request_cards(
    notices: impl DoubleEndedIterator<Item = (usize, Uuid, RequestNotice)>,
) -> impl Iterator<Item = Uuid> {
    let mut updated = HashSet::new();
    let mut continued = HashSet::new();
    notices.rev().filter_map(move |(request, prompt, notice)| {
        let superseded = match notice {
            RequestNotice::Started => updated.contains(&request),
            RequestNotice::Updated => {
                updated.insert(request);
                !continued.insert(request)
            }
            RequestNotice::Resumed => !continued.insert(request),
        };
        superseded.then_some(prompt)
    })
}

#[test]
fn boss_request_continuations_collapse_superseded_cards() {
    use RequestNotice::{Resumed, Started, Updated};

    let id = Uuid::from_u128;
    let notices = [
        (0, id(1), Started),
        (1, id(2), Started),
        (0, id(3), Updated),
        (0, id(4), Resumed),
        (0, id(5), Updated),
        (2, id(6), Updated),
        (0, id(7), Resumed),
        (0, id(8), Resumed),
    ];
    let collapsed = |count| {
        superseded_boss_request_cards(notices[..count].iter().copied()).collect::<Vec<_>>()
    };
    assert!(collapsed(2).is_empty());
    assert_eq!(collapsed(3), [id(1)]);
    assert_eq!(collapsed(4), [id(3), id(1)]);
    assert_eq!(collapsed(6), [id(4), id(3), id(1)]);
    assert_eq!(collapsed(7), [id(5), id(4), id(3), id(1)]);
    assert_eq!(collapsed(8), [id(7), id(5), id(4), id(3), id(1)]);
    assert_eq!(
        superseded_boss_request_cards(notices[2..].iter().copied()).collect::<Vec<_>>(),
        [id(7), id(5), id(4), id(3)],
    );
}

fn started_boss_chat_outcomes(
    state: &waku_protocol::boss::BossState,
    request_turns: &HashMap<Uuid, usize>,
    outcome_requests: &mut HashMap<Uuid, Uuid>,
) -> HashMap<Uuid, Vec<usize>> {
    use waku_protocol::boss::EmployeeLifecycle;

    // A start is historical. Keep it through blockers, completion and roster
    // retirement, and show it just once even when several workers contribute.
    let owners: HashMap<_, _> = state.chat_requests.iter()
        .flat_map(|request| request.employees.iter().map(move |&id| (id, request.id)))
        .collect();
    let mut started = HashMap::new();
    for employee in state.employees.iter().chain(state.retired_employees.iter()) {
        if matches!(employee.lifecycle(), EmployeeLifecycle::Queued | EmployeeLifecycle::Dispatching) {
            continue;
        }
        if let Some(link) = &employee.assignment
            && let Some(&request) = owners.get(&employee.session_id)
        {
            started.entry(link.outcome_id).or_insert(request);
        }
    }
    let mut latest_prompts = HashMap::new();
    for (index, prompt) in state.chat_prompts.iter().enumerate() {
        let Some(&request) = request_turns.get(&prompt.id) else {
            continue;
        };
        let candidate = (prompt.submitted_at, index, prompt.id);
        let latest = latest_prompts.entry(state.chat_requests[request].id).or_insert(candidate);
        *latest = candidate.max(*latest);
    }
    outcome_requests.clear();
    let mut grouped = HashMap::<Uuid, Vec<usize>>::new();
    for (index, outcome) in state.outcomes.iter().enumerate() {
        if outcome.outcome.trim().is_empty() {
            continue;
        }
        if let Some(&request) = outcome.assignments.iter()
            .find_map(|attempt| owners.get(&attempt.session))
            .or_else(|| started.get(&outcome.id))
        {
            outcome_requests.insert(outcome.id, request);
        }
        // Settled assignments survive reassignment of the same employee.
        let owner = outcome.assignments.iter()
            .filter(|attempt| attempt.settled.is_some())
            .find_map(|attempt| owners.get(&attempt.session))
            .or_else(|| started.get(&outcome.id));
        if let Some(&request) = owner {
            let anchor = latest_prompts.get(&request).map_or(request, |&(_, _, id)| id);
            grouped.entry(anchor).or_default().push(index);
        }
    }
    grouped
}

impl Waku {
    /// The modal can host a task without changing workspace selection.
    pub(super) fn transcript_session_id(&self) -> Option<Uuid> {
        self.attention_session_id()
    }

    pub(super) fn transcript_session(&self) -> Option<&AgentSession> {
        let id = self.transcript_session_id()?;
        self.state.sessions.iter().find(|session| session.id == id)
    }

    pub(super) fn transcript_workspace_path(&self) -> Option<&Path> {
        self.workspace_path_for_session(self.transcript_session()?)
    }

    pub(super) fn transcript_boss_chat_key(&self) -> Option<waku_client::DaemonKey> {
        self.boss_chat_key_for(self.transcript_session()?)
    }

    pub(super) fn has_boss_chat_rows(&self, session: &AgentSession) -> bool {
        self.boss_chat_key_for(session)
            .and_then(|key| self.boss_ui.states.get(&key))
            .is_some_and(|state| !state.chat_appearances.is_empty() || state.chat_timeline.cleared.is_some())
    }

    /// One list row per message plus each ordered non-message turn block.
    pub(super) fn transcript_row_count(&self) -> usize {
        self.refresh_transcript_row_kinds()
    }

    /// Refold the cached row kinds, but only when the transcript they were
    /// folded from actually changed. Returns the row count.
    ///
    /// `render` calls this on every frame and folding is O(turns × messages) —
    /// a long session pays tens of thousands of operations plus a handful of
    /// allocations to rebuild rows that are almost always identical to the ones
    /// already cached. The fingerprint is one allocation-free linear pass, so a
    /// settled transcript now costs a scan instead of a fold.
    pub(super) fn refresh_transcript_row_kinds(&self) -> usize {
        let fingerprint = self.scan_transcript_rows_fingerprint();
        self.transcript_frame_scan
            .set(Some((self.transcript_frame_epoch.get(), fingerprint)));
        self.fold_transcript_row_kinds_if_stale(fingerprint)
    }

    /// `refresh_transcript_row_kinds` inside a `render_transcript` pass.
    ///
    /// The row builders reach this once per visible row per frame, and the
    /// fingerprint scan is O(transcript) — so after the pass's first scan the
    /// rest reuse `transcript_frame_scan`. `render_transcript` bumps
    /// `transcript_frame_epoch` at its top, and nothing can mutate the
    /// session mid-draw, so the fingerprint cannot move until the next pass.
    pub(super) fn refresh_transcript_row_kinds_for_frame(&self) -> usize {
        let epoch = self.transcript_frame_epoch.get();
        let fingerprint = match self.transcript_frame_scan.get() {
            Some((scan_epoch, fingerprint)) if scan_epoch == epoch => fingerprint,
            _ => {
                let fingerprint = self.scan_transcript_rows_fingerprint();
                self.transcript_frame_scan.set(Some((epoch, fingerprint)));
                fingerprint
            }
        };
        self.fold_transcript_row_kinds_if_stale(fingerprint)
    }

    /// Start a `render_transcript` pass: the first
    /// `refresh_transcript_row_kinds` of the pass scans and later
    /// `refresh_transcript_row_kinds_for_frame` calls reuse that scan.
    pub(super) fn begin_transcript_frame(&self) {
        self.transcript_frame_epoch
            .set(self.transcript_frame_epoch.get().wrapping_add(1));
    }

    pub(super) fn transcript_tool_call_visibility(&self) -> ToolCallVisibility {
        if self.transcript_search_open() {
            ToolCallVisibility::ShowAll
        } else {
            self.state.tool_call_visibility
        }
    }

    pub(super) fn refresh_transcript_activity_visibility(
        &self,
        previous_rows: Option<Vec<TranscriptRowKind>>,
    ) {
        if let Some(previous_rows) = previous_rows {
            self.splice_active_transcript_rows_after_visibility_change(&previous_rows);
            let count = self.active_transcript_rows().item_count();
            self.remeasure_transcript_rows(0..count);
        }
    }

    fn scan_transcript_rows_fingerprint(&self) -> u64 {
        let boss_revision = self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.states.get(&key))
            .map_or(0, |state| {
                // Mix these separately because a live event can advance both.
                let revision = mix(EMPTY_TRANSCRIPT_FINGERPRINT, state.revision);
                mix(revision, state.chat_appearances.len() as u64)
            });
        let revision = mix_turn_id(boss_revision, self.boss_ui.chat_reading.marker);
        // Employee sessions can start or stop without a Boss roster revision.
        let tasks = self.boss_chat_task_count();
        self.boss_ui.transcript_task_count.set(tasks);
        let revision = mix(revision, tasks as u64);
        // The queued card's presence lives in `boss_ui`, not the session —
        // a ticket entering or leaving `Queued` must move the fingerprint
        // or the tail row would appear and drop without a refold.
        let queued_card = self.selected_queued_employee().is_some() as u64;
        // The window sentinel lives in `transcript_views` — paging state
        // moving refolds the top row.
        let windowed = self
            .transcript_session_id()
            .and_then(|id| self.transcript_views.get(&id))
            .map_or(0, |view| {
                mix(
                    view.revision,
                    (view.has_more_before as u64) << 1
                        | view.loading_before as u64
                        | (view.has_more_after as u64) << 2
                        | (view.loading_after as u64) << 3,
                )
            });
        // Counsel card rows live in `boss_ui` too: a proposal landing or a
        // record arriving through a state push must refold the transcript.
        let counsel = self
            .transcript_session_id()
            .and_then(|id| self.counsel_state_for_session(id))
            .map_or(0, |(_, state)| state.revision);
        mix(
            mix(
                mix(
                    mix(
                        self.transcript_session()
                            .map_or(EMPTY_TRANSCRIPT_FINGERPRINT, |session| {
                                transcript_rows_fingerprint(
                                    session,
                                    &self.expanded_turns,
                                    self.blocked_checkpoint_turn(session.id),
                                ) ^ transcript_activity_fingerprint(
                                    session,
                                    self.transcript_tool_call_visibility(),
                                    self.boss_chat_key_for(session).is_some(),
                                )
                            }),
                        revision,
                    ),
                    queued_card,
                ),
                windowed,
            ),
            mix(
                counsel,
                self.transcript_session_id()
                    .map_or(0, |id| self.pending_transcript_fingerprint(id)),
            ),
        )
    }

    fn fold_transcript_row_kinds_if_stale(&self, fingerprint: u64) -> usize {
        if self.transcript_row_kinds_fingerprint.get() != Some(fingerprint) {
            let mut next_kinds = self.selected_transcript_row_kinds();
            let session = self.transcript_session();
            let mut contexts = self.transcript_reference_contexts.borrow_mut();
            contexts.clear();
            if let Some(session) = session {
                let boss_chat = self.transcript_boss_chat_key().is_some();
                let mut seen = HashSet::new();
                for prompt in session
                    .messages
                    .iter()
                    .filter(|message| message.role == MessageRole::User)
                {
                    if let Some(turn_id) = prompt.turn_id
                        && seen.insert(turn_id)
                    {
                        if let Some(context) = prompt
                            .reference_context
                            .as_ref()
                            .or_else(|| prompt.report_trigger.as_ref()?.reference_context.as_ref())
                        {
                            contexts.insert(turn_id, context.clone());
                        } else if boss_chat
                            && let Some(context) = single_project_prompt_context(&prompt.content)
                        {
                            contexts.insert(turn_id, context);
                        }
                    }
                }
            }
            let fade = retain_fading_working_indicator(
                &mut next_kinds,
                session.map(|session| session.id),
                session
                    .and_then(|session| session.turns.last())
                    .map(|turn| turn.id),
                self.working_indicator_session.get(),
                self.working_indicator_fade.get(),
                Instant::now(),
            );
            self.working_indicator_fade.set(fade);
            self.working_indicator_session.set(
                session
                    .map(|session| session.id)
                    .filter(|_| next_kinds.contains(&TranscriptRowKind::WorkingIndicator)),
            );
            let queued_fade = retain_fading_queued_card(
                &mut next_kinds,
                session.map(|session| session.id),
                self.queued_card_session.get(),
                self.queued_card_fade.get(),
                Instant::now(),
            );
            self.queued_card_fade.set(queued_fade);
            self.queued_card_session.set(
                session
                    .map(|session| session.id)
                    .filter(|_| next_kinds.contains(&TranscriptRowKind::QueuedEmployee)),
            );
            *self.boss_chat_row_positions.borrow_mut() = self.transcript_boss_chat_key()
                .and_then(|key| Some((session?, self.boss_ui.states.get(&key)?)))
                .map_or_else(BossChatRowPositions::default, |(session, state)| {
                    self.boss_chat_row_positions(&next_kinds, session, state)
                });
            *self.transcript_row_kinds.borrow_mut() = next_kinds;
            self.transcript_row_kinds_fingerprint.set(Some(fingerprint));
        }
        self.transcript_row_kinds.borrow().len()
    }

    pub(super) fn selected_transcript_row_kinds(&self) -> Vec<TranscriptRowKind> {
        let Some(session) = self.transcript_session() else {
            return Vec::new();
        };
        let pending = self.blocked_checkpoint_turn(session.id);
        // A bounded window's top edge earns a sentinel row — the trigger
        // scrolling reaches for the previous page.
        let view = self.transcript_views.get(&session.id);
        let windowed = view.is_some_and(|view| view.has_more_before);
        let visibility = self.transcript_tool_call_visibility();
        if let Some(key) = self.transcript_boss_chat_key() {
            let mut rows = Vec::new();
            if let Some(state) = self.boss_ui.states.get(&key) {
                rows = self.project_boss_chat(state);
                if self.boss_ui.chat_reading.session == Some(session.id)
                    && let Some(marker) = self.boss_ui.chat_reading.marker
                    && let Some(index) = self.boss_unread_group_start(
                        &self.boss_chat_row_positions(&rows, session, state), state, marker,
                    )
                {
                    rows.insert(index, TranscriptRowKind::BossUnreadDivider(marker));
                }
            }
            self.append_pending_prompt_rows(session.id, &mut rows);
            if (self.boss_chat_working_since().is_some() || self.boss_chat_task_count() > 0)
                && !rows.contains(&TranscriptRowKind::WorkingIndicator)
            {
                rows.push(TranscriptRowKind::WorkingIndicator);
            }
            return rows;
        }
        let mut rows = folded_transcript_rows_with_visibility(
            session,
            &self.expanded_turns,
            pending,
            visibility,
            self.transcript_landing_id(session.id),
        );
        // Counsel's recommendations splice into the folded flow at their
        // originating positions — content and status stay live reads.
        if let Some((_, state)) = self.counsel_state_for_session(session.id) {
            let partial = view.is_some_and(|view| view.has_more_before || view.has_more_after);
            splice_counsel_rows(&mut rows, session, &state.recommendations, partial);
        }
        self.append_pending_prompt_rows(session.id, &mut rows);
        if windowed {
            rows.insert(0, TranscriptRowKind::HistoryBoundary);
        }
        if self
            .transcript_views
            .get(&session.id)
            .is_some_and(|view| view.has_more_after)
        {
            rows.push(TranscriptRowKind::FutureBoundary);
        }
        // The queued card is the transcript's live tail — below the last row,
        // and the only row on an employee shell that has no turns yet.
        if self.selected_queued_employee().is_some() {
            rows.push(TranscriptRowKind::QueuedEmployee);
        }
        rows
    }

    fn boss_transcript_event_id(
        &self,
        session: &AgentSession,
        row: TranscriptRowKind,
    ) -> Option<Uuid> {
        match row {
            TranscriptRowKind::Message(index) => session.messages.get(index).map(|message| message.id),
            TranscriptRowKind::BossChatDeliverable(id) | TranscriptRowKind::BossChatContext(id) => Some(id),
            _ => None,
        }
    }

    fn boss_chat_prompt_id(
        &self,
        session: &AgentSession,
        row: TranscriptRowKind,
    ) -> Option<Uuid> {
        match row {
            TranscriptRowKind::PendingPrompt(id) => Some(id),
            _ => self
                .transcript_prompt_message(session, row)
                .filter(|message| message.role == MessageRole::User)
                .map(|message| message.id),
        }
    }

    pub(super) fn boss_chat_top_padding(
        &self,
        key: waku_client::DaemonKey,
        previous: Option<TranscriptRowKind>,
        row: TranscriptRowKind,
    ) -> f32 {
        use TranscriptRowKind::*;

        if matches!(row, BossUnreadDivider(_)) || matches!(previous, Some(BossUnreadDivider(_))) {
            return BOSS_DIVIDER_GAP;
        }
        let Some(previous) = previous else {
            return 22.0;
        };
        if matches!(previous, HistoryBoundary | FutureBoundary) {
            // Boundary rows supply their own spacing.
            return BOSS_CHAT_GROUP_GAP;
        }

        let (Some(session), Some(state)) =
            (self.transcript_session(), self.boss_ui.states.get(&key))
        else {
            return BOSS_CHAT_MESSAGE_GAP;
        };
        let reader = &self.boss_ui.chat_reading;
        let spacing = |row| {
            let prompt = self.boss_chat_prompt_id(session, row);
            let id = self.boss_transcript_event_id(session, row);
            let appearance = id.and_then(|id| {
                state.chat_appearances.get(*reader.appearances.get(&id)?)
                    .filter(|appearance| appearance.id == id)
            });
            let collapsed = if let Some(quote) = appearance.filter(|row| row.repeated_context) {
                !reader.expanded_quotes.contains(&quote.id)
            } else {
                id.and_then(|id| self.boss_context_event(id)).is_some_and(|event| {
                    if reader.expanded_cards.contains(&event.id) {
                        return false;
                    }
                    reader.settled_cards.contains(&event.id)
                        || matches!(&event.content, EventContent::Outcome { text, .. }
                            if event.task_id.is_some() && !text.contains(['\r', '\n'])
                                && self.boss_timeline_message(event.id)
                                    .is_none_or(|message| matches!(message.notice,
                                        None | Some(TranscriptNotice::BossOutcomeCompleted { .. }))))
                })
            };
            (prompt, appearance, collapsed)
        };
        let (prompt, appearance, collapsed) = spacing(row);
        let (previous_prompt, previous_appearance, previous_collapsed) = spacing(previous);
        let follows_quote = previous_appearance.filter(|quote| quote.repeated_context)
            .is_some_and(|quote| {
                appearance.is_some_and(|row| quote.group_id == row.group_id)
                    || prompt.and_then(|id| state.chat_prompts.get(*reader.prompts.get(&id)?))
                        .is_some_and(|prompt| prompt.reply_appearance == Some(quote.id))
            });
        if let (Some(previous), Some(current)) = (previous_prompt, prompt) {
            // A visible request card ends the group, even when both cards are collapsed.
            return match reader.request_turns.get(&previous) {
                Some(request) if reader.request_turns.get(&current) != Some(request) => BOSS_CHAT_MESSAGE_GAP,
                _ => BOSS_CHAT_ITEM_GROUP_GAP,
            };
        }
        if follows_quote || matches!(row, ResponseFooter(..)) {
            BOSS_CHAT_ITEM_GROUP_GAP
        } else if collapsed && previous_collapsed {
            BOSS_CHAT_COLLAPSED_GAP
        } else {
            BOSS_CHAT_MESSAGE_GAP
        }
    }

    pub(super) fn toggle_boss_chat_disclosure(
        &mut self,
        kind: TranscriptRowKind,
        id: Uuid,
        quote: bool,
    ) {
        self.boss_ui.chat_reading.waiting = None;
        self.pin_transcript_for_disclosure();
        let kinds = self.transcript_row_kinds.borrow();
        let row = kinds.iter().position(|candidate| *candidate == kind);
        let previous = row.and_then(|row| row.checked_sub(1)).map(|row| kinds[row]);
        let key = self.transcript_boss_chat_key();
        let rows = self.active_transcript_rows();
        let top = rows.logical_scroll_top();
        let spacing_row = row.and_then(|row| {
            if top.item_ix == row + 1 {
                kinds.get(row + 1).copied().map(|next| (Some(kind), next))
            } else if top.item_ix <= row {
                Some((previous, kind))
            } else {
                None
            }
        });
        let spacing = key.zip(spacing_row).map(|(key, (previous, kind))| {
            (key, previous, kind, self.boss_chat_top_padding(key, previous, kind))
        });
        let reader = &mut self.boss_ui.chat_reading;
        let expanded = if quote { &mut reader.expanded_quotes } else { &mut reader.expanded_cards };
        if !expanded.remove(&id) {
            expanded.insert(id);
        }

        if let Some(row) = row {
            if let Some((key, previous, kind, old_top)) = spacing {
                self.preserve_boss_chat_row_spacing(key, previous, kind, old_top);
            }
            self.remeasure_transcript_rows(row..(row + 2).min(kinds.len()));
        }
    }

    pub(super) fn expand_settled_boss_event(&mut self, appearance_id: Uuid, row_index: usize) -> bool {
        let reader = &mut self.boss_ui.chat_reading;
        if !reader.settled_cards.contains(&appearance_id)
            || !reader.events.contains_key(&appearance_id)
            || !reader.expanded_cards.insert(appearance_id)
        {
            return false;
        }

        let row_count = self.transcript_row_kinds.borrow().len();
        self.remeasure_transcript_rows(row_index..(row_index + 2).min(row_count));
        true
    }

    fn preserve_boss_chat_row_spacing(
        &self,
        key: waku_client::DaemonKey,
        previous: Option<TranscriptRowKind>,
        kind: TranscriptRowKind,
        old_padding: f32,
    ) {
        let delta = px(self.boss_chat_top_padding(key, previous, kind) - old_padding);
        if delta != Pixels::ZERO {
            let rows = self.active_transcript_rows();
            let mut top = rows.logical_scroll_top();
            top.offset_in_item += delta;
            rows.scroll_to(top);
        }
    }

    fn boss_chat_row_positions(
        &self,
        rows: &[TranscriptRowKind],
        session: &AgentSession,
        state: &waku_protocol::boss::BossState,
    ) -> BossChatRowPositions {
        let mut positions = BossChatRowPositions::default();
        let appearances = &self.boss_ui.chat_reading.appearances;
        // Only adjacent admitted turns share a card. A divider or event ends the run.
        let reader = &self.boss_ui.chat_reading;
        let mut previous_turn = None;
        for (index, &row) in rows.iter().enumerate() {
            let event_id = self.boss_transcript_event_id(session, row);
            let turn = event_id
                .and_then(|id| Some((id, *reader.request_turns.get(&id)?)));
            if let (Some((previous, request)), Some((id, current))) = (previous_turn, turn)
                && request == current
            {
                positions.hidden_request_cards.insert(previous);
                // Starts are indexed by submission time, which can differ from display order.
                if let Some(source) = positions.outcome_sources.remove(&previous)
                    .or_else(|| reader.started_outcomes.contains_key(&previous).then_some(previous))
                {
                    positions.outcome_sources.insert(id, source);
                }
            }
            previous_turn = turn;
            if matches!(row, TranscriptRowKind::BossUnreadDivider(_)) {
                positions.divider = Some(index);
            }
            if let Some(appearance) = event_id
                .and_then(|id| {
                    let &index = appearances.get(&id)?;
                    state.chat_appearances.get(index).filter(|row| row.id == id)
                })
            {
                positions.appearances.insert(appearance.id, index);
                positions.groups.entry(appearance.group_id).or_insert(index);
            }
        }
        positions
    }

    fn boss_unread_group_start(
        &self,
        positions: &BossChatRowPositions,
        state: &waku_protocol::boss::BossState,
        event_id: Uuid,
    ) -> Option<usize> {
        let &index = self.boss_ui.chat_reading.appearances.get(&event_id)?;
        let appearance = state.chat_appearances.get(index)
            .filter(|row| !row.repeated_context && row.event_id == event_id)?;
        positions.groups.get(&appearance.group_id).copied()
    }

    pub(super) fn index_boss_chat_rows(&mut self) {
        let Some(key) = self.transcript_boss_chat_key() else {
            return;
        };
        let Some(state) = self.boss_ui.states.get(&key) else {
            return;
        };
        let indexed_state = Some((key, state.revision, state.chat_appearances.len()));
        if self.boss_ui.chat_reading.indexed_state == indexed_state {
            return;
        }

        // An offscreen disclosure can change the leading gap of the first
        // visible row. The list preserves the row offset, including that gap.
        let top = self.active_transcript_rows().logical_scroll_top().item_ix;
        let spacing = {
            let kinds = self.transcript_row_kinds.borrow();
            top.checked_sub(1)
                .and_then(|index| kinds.get(index))
                .zip(kinds.get(top))
                .map(|(&previous, &kind)| {
                    (previous, kind, self.boss_chat_top_padding(key, Some(previous), kind))
                })
        };

        let reader = &mut self.boss_ui.chat_reading;
        reader.indexed_state = indexed_state;
        reader.appearances = state.chat_appearances
            .iter().enumerate().map(|(index, row)| (row.id, index)).collect();
        use waku_protocol::boss_chat::RequestStatus;
        reader.coordinators = state.chat_requests.iter().enumerate()
            .filter(|(_, request)| matches!(request.status, RequestStatus::Active | RequestStatus::Blocked))
            .filter_map(|(index, request)| Some((request.coordinator_session?, index)))
            .collect();
        reader.request_sessions = state.chat_requests.iter()
            .filter_map(|request| Some((request.id, request.coordinator_session?)))
            .collect();
        reader.events = state.chat_events
            .iter().enumerate().map(|(index, event)| (event.id, index)).collect();
        let plans: HashMap<_, _> = state.deliverables.iter()
            .filter_map(|file| Some((file.id, file.plan_id?)))
            .collect();
        reader.latest_plan_events.clear();
        reader.revised_plan_events.clear();
        for event in &state.chat_events {
            if let waku_protocol::boss_chat::EventContent::Deliverable { deliverable_id } = event.content
                && let Some(&plan) = plans.get(&deliverable_id)
                && reader.latest_plan_events.insert(plan, event.id).is_some()
            {
                reader.revised_plan_events.insert(event.id);
            }
        }
        reader.deliverable_completions = state.chat_events.iter().filter_map(|event| {
            use waku_protocol::boss_chat::EventContent;
            let parent = event.parent_id?;
            let artifact = state.chat_events.get(*reader.events.get(&parent)?)?;
            (matches!(event.content, EventContent::Outcome { .. })
                && matches!(artifact.content, EventContent::Deliverable { .. })).then_some(parent)
        }).collect();
        reader.replies = state.chat_prompts.iter().enumerate()
            .filter_map(|(index, prompt)| Some((prompt.reply_to?, index))).collect();
        reader.proposal_approval_prompts = state.chat_prompts.iter().enumerate()
            .filter(|(_, prompt)| prompt.text == waku_protocol::boss_chat::APPROVE_PROPOSAL)
            .filter_map(|(index, prompt)| Some((prompt.reply_to?, index)))
            .collect();
        let open_requests: HashSet<_> = state.chat_requests.iter()
            .filter(|request| request.status != RequestStatus::Cancelled)
            .map(|request| request.id)
            .collect();
        reader.approvable_proposals = state.chat_events.iter()
            .filter(|event| open_requests.contains(&event.request_id)
                && event.content.is_proposal())
            .map(|event| event.id)
            .collect();
        reader.prompts = state.chat_prompts
            .iter().enumerate().map(|(index, prompt)| (prompt.id, index)).collect();
        let proposal_ids: HashSet<_> = state.chat_events.iter()
            .filter(|event| event.content.is_proposal())
            .map(|event| event.id)
            .collect();
        let replied_proposals: HashSet<_> = state.chat_prompts.iter()
            .filter(|prompt| prompt.text != waku_protocol::boss_chat::APPROVE_PROPOSAL)
            .filter_map(|prompt| prompt.reply_to.filter(|id| proposal_ids.contains(id)))
            .collect();
        let superseded_proposals: HashSet<_> = state.chat_events.iter().filter_map(|event| {
            let prompt = state.chat_prompts.get(*reader.prompts.get(&event.parent_id?)?)?;
            let target = event.revised_proposal_target(prompt)?;
            let original = state.chat_events.get(*reader.events.get(&target)?)?;
            (original.content.is_proposal() && original.request_id == event.request_id)
                .then_some(target)
        }).collect();
        // Only admitted coordinator turns get a request link. Status checks,
        // cancellations and replies delivered directly to an employee do not.
        reader.request_turns = state.chat_requests.iter().enumerate()
            .filter(|(_, request)| request.coordinator_session.is_some())
            .flat_map(|(index, request)| request.coordinator_turns.keys().map(move |&id| (id, index)))
            .collect();
        // Preserve manual expansion across snapshots only while the card stays settled.
        let employees: HashMap<_, _> = state.retired_employees.iter().chain(state.employees.iter())
            .map(|employee| (employee.session_id, employee)).collect();
        let previous = std::mem::take(&mut reader.settled_cards);
        let approved_proposals: HashSet<_> = reader.proposal_approval_prompts.values().filter_map(|&index| {
            let prompt = &state.chat_prompts[index];
            let request = reader.request_turns.get(&prompt.id)
                .and_then(|&index| state.chat_requests.get(index));
            approved_proposal(prompt, request)
        }).collect();
        for id in approved_proposals.difference(&reader.approved_proposals)
            .chain(superseded_proposals.difference(&reader.superseded_proposals))
        {
            reader.expanded_cards.remove(id);
        }
        reader.settled_cards.extend(&approved_proposals);
        reader.settled_cards.extend(replied_proposals);
        reader.settled_cards.extend(&superseded_proposals);
        reader.approved_proposals = approved_proposals;
        reader.superseded_proposals = superseded_proposals;
        for event in &state.chat_events {
            if let waku_protocol::boss_chat::EventContent::Blocker { text, .. } = &event.content
                && let Some(employee) = event.task_id.and_then(|id| employees.get(&id))
                && employee.blocker_event_id.map_or_else(
                    || employee.blocker.as_ref() != Some(text),
                    |current| current != event.id,
                )
            {
                reader.settled_cards.insert(event.id);
            }
        }
        for (&prompt, &index) in &reader.request_turns {
            if state.chat_requests[index].status == RequestStatus::Completed {
                reader.settled_cards.insert(prompt);
            }
        }
        // Prompt submission order stays chronological even when a reply is
        // displayed next to an earlier event.
        reader.settled_cards.extend(superseded_boss_request_cards(
            state.chat_prompts.iter().filter_map(|prompt| {
                let &index = reader.request_turns.get(&prompt.id)?;
                let notice = request_notice_kind(
                    prompt,
                    state.chat_requests.get(index),
                    state.chat_timeline.notices.get(&prompt.id).copied(),
                )?;
                Some((index, prompt.id, notice))
            }),
        ));
        reader.settled_cards.extend(
            state.planning.iter()
                .filter(|plan| plan.finalized_at.is_some())
                .map(|plan| plan.id),
        );
        reader.expanded_cards.retain(|id| reader.settled_cards.contains(id));
        reader.started_outcomes = started_boss_chat_outcomes(
            state, &reader.request_turns, &mut reader.outcome_requests,
        );
        reader.incoming = Self::boss_incoming_events(state);
        // Keep unread originals in service order. Scrolling removes the
        // crossed events locally until the next state revision reindexes.
        reader.unread = state
            .chat_appearances
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                !row.repeated_context
                    && !self.state.boss_chat_seen_events.contains(&row.event_id)
                    && !reader.replies.contains_key(&row.event_id)
                    && reader.incoming.contains(&row.event_id)
            })
            .map(|(index, row)| (index, row.event_id))
            .collect();

        // Status can change the height without changing the row sequence.
        let settled = &self.boss_ui.chat_reading.settled_cards;
        if &previous != settled {
            if let Some((before @ TranscriptRowKind::BossChatContext(id), kind, padding)) = spacing
                && previous.contains(&id) != settled.contains(&id)
            {
                self.preserve_boss_chat_row_spacing(key, Some(before), kind, padding);
            }
            let rows = self.transcript_row_kinds.borrow();
            let list = self.active_transcript_rows();
            let mut after_card = None;
            for (index, kind) in rows.iter().enumerate() {
                if let TranscriptRowKind::BossChatContext(id) = kind
                    && previous.contains(id) != settled.contains(id)
                {
                    // A visible card can shrink above the passage even though
                    // the list already holds the first visible row steady.
                    if index >= top && after_card.is_none()
                        && let Some(TranscriptRowKind::BossChatContext(next)
                            | TranscriptRowKind::BossChatDeliverable(next)) = rows.get(index + 1)
                        && let Some(bounds) = list.bounds_for_item(index + 1)
                        && bounds.top() < list.viewport_bounds().bottom()
                    {
                        after_card = Some((*next, bounds.top() - list.viewport_bounds().top()));
                    }
                    self.remeasure_transcript_rows(index..(index + 2).min(rows.len()));
                }
            }
            self.boss_ui.chat_reading.after_card = after_card;
        }
    }

    pub(super) fn boss_incoming_events(state: &waku_protocol::boss::BossState) -> HashSet<Uuid> {
        let artifacts: HashSet<_> = state.deliverables.iter().map(|artifact| artifact.id).collect();
        state.chat_events.iter().filter_map(|event| {
            if state.chat_timeline.live.contains(&event.id) { return None; }
            match event.content {
                EventContent::Deliverable { deliverable_id } if !artifacts.contains(&deliverable_id) => None,
                _ => Some(event.id),
            }
        }).collect()
    }

    /// Seed the divider and its landing before mounting the transcript list.
    /// Keep the loading surface mounted while the target's page is fetched.
    pub(super) fn prepare_boss_chat_landing(&mut self, cx: &mut Context<Self>) -> Option<Uuid> {
        let key = self.transcript_boss_chat_key()?;
        let session = self.transcript_session()?;
        let session_id = session.id;
        self.boss_ui.states.get(&key)?;
        let opening = self.boss_ui.chat_reading.session != Some(session_id);
        if !opening && self.boss_ui.chat_reading.opening_landing.is_none() {
            return None;
        }
        if opening {
            self.index_boss_chat_rows();
            let first = self.boss_ui.chat_reading.unread.first().map(|&(_, id)| id);
            let search_landing = self.transcript_landing.as_ref().is_some_and(|(_, landing)| {
                matches!(landing, TranscriptLanding::MatchReveal(_))
            });
            let parked_landing = matches!(
                self.saved_transcript_landing(session_id),
                Some(TranscriptLanding::EntryPosition { entry_id, .. })
                    if self.transcript_scroll_entry_row(entry_id).is_some()
            );
            let reader = &mut self.boss_ui.chat_reading;
            reader.session = Some(session_id);
            reader.arrivals.clear();
            reader.marker = first;
            reader.desired = first;
            reader.opening_landing = first.filter(|_| !search_landing && !parked_landing);
            reader.wheel = self.transcript_last_wheel_scroll.get();
            reader.scrollbar_input_revision = self.transcript_scrollbar.input_revision();
        }
        self.sync_transcript_rows();
        let target = self.boss_ui.chat_reading.opening_landing?;
        let divider = self.boss_chat_row_positions.borrow().divider.filter(|&index| {
            self.transcript_row_kinds.borrow().get(index)
                == Some(&TranscriptRowKind::BossUnreadDivider(target))
        });
        if let Some(index) = divider {
            self.boss_ui.chat_reading.opening_landing = None;
            self.transcript_anchor_following.set(false);
            self.transcript_is_scrolled.set(true);
            self.transcript_tail_recheck.set(false);
            self.active_transcript_rows().scroll_to(ListOffset {
                item_ix: index.saturating_sub(1),
                offset_in_item: Pixels::ZERO,
            });
            return None;
        }

        if !self.load_older_boss_page(key, cx) {
            self.boss_ui.chat_reading.opening_landing = None;
        }
        self.boss_ui.chat_reading.opening_landing.map(|_| session_id)
    }

    // GPUI's implicit end anchor follows even a same-row height change.
    // Materialize the current offset while the old measurements still exist.
    pub(super) fn hold_boss_viewport(&self) {
        let rows = self.active_transcript_rows();
        if self.transcript_scrollbar.is_grabbed() || rows.item_count() == 0
            || self.boss_chat_row_positions.borrow().appearances.is_empty()
        {
            return;
        }
        pin_disclosure_rows(rows, self.boss_ui.chat_reading.space
            + px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE));
        if rows.logical_scroll_top().item_ix < rows.item_count() {
            self.transcript_is_scrolled.set(true);
            self.transcript_tail_recheck.set(false);
        }
    }

    pub(super) fn place_boss_reply(&mut self, active: bool, cx: &mut Context<Self>) {
        let Some(key) = self.transcript_boss_chat_key() else { return };
        let Some(state) = self.boss_ui.states.get(&key) else { return };
        let list = self.active_transcript_rows().clone();
        let viewport = list.viewport_bounds();
        let bottom = viewport.bottom() - px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE);
        let height = bottom - viewport.top();
        if height <= Pixels::ZERO { return; }
        let reader = &mut self.boss_ui.chat_reading;
        if reader.waiting.as_ref().is_some_and(|wait| !active
            || self.transcript_selection.selection.borrow().is_dragging()
            || !self.transcript_selection.selection.borrow().is_empty()
            || self.transcript_scrollbar.is_grabbed()
            || wait.scrollbar != self.transcript_scrollbar.input_revision()
            || wait.wheel != self.transcript_last_wheel_scroll.get())
        {
            reader.waiting = None;
        }
        let tail = list.item_count().checked_sub(1).and_then(|i| list.bounds_for_item(i));
        if reader.space > Pixels::ZERO && let Some(tail) = tail {
            let remaining = (bottom - tail.bottom()).max(Pixels::ZERO);
            if remaining < reader.space {
                reader.space = remaining;
                cx.notify();
            }
        }
        if let Some((id, y)) = reader.after_card.take()
            && reader.waiting.is_none()
            && reader.wheel == self.transcript_last_wheel_scroll.get()
            && reader.scrollbar_input_revision == self.transcript_scrollbar.input_revision()
            && !self.transcript_scrollbar.is_grabbed()
            && let Some(&index) = self.boss_chat_row_positions.borrow().appearances.get(&id)
            && let Some(bounds) = list.bounds_for_item(index)
        {
            let delta = bounds.top() - viewport.top() - y;
            if delta.abs() > px(0.5) {
                let mut top = list.logical_scroll_top();
                if top.item_ix == 0 && top.offset_in_item + delta < Pixels::ZERO {
                    top.offset_in_item += delta;
                    list.scroll_to(top);
                } else {
                    list.scroll_by(delta);
                }
                cx.notify();
            }
        }
        let Some(wait) = &mut reader.waiting else { return };
        let response = wait.response;
        if response.is_none() && (wait.card_shown || !reader.request_turns.contains_key(&wait.prompt)) {
            return;
        }
        let target = response.unwrap_or(wait.prompt);
        let positions = self.boss_chat_row_positions.borrow();
        let Some(&index) = positions.appearances.get(&target) else { return };
        let Some(bounds) = list.bounds_for_item(index) else { return };
        // Leave room for the gap and event heading above the first text line.
        let heading = px(48.).min(height * 0.5);
        let midpoint = viewport.top() + height * 0.5;
        let overflow = bounds.bottom() - bottom;
        let oversized = bounds.size.height > height;
        let distance = if oversized {
            bounds.top() - viewport.top()
        } else if response.is_none() && overflow > Pixels::ZERO {
            (bounds.bottom() - midpoint + heading).min(bounds.top() - viewport.top()).max(overflow)
        } else if state.chat_timeline.live.contains(&target) {
            (bounds.top() + heading - midpoint).max(Pixels::ZERO)
        } else {
            overflow
        };
        if response.is_some() || oversized {
            reader.waiting = None;
        } else {
            wait.card_shown = true;
        }
        if distance > px(0.5) {
            // Keep an explicit offset even in a short, bottom-aligned chat.
            let mut top = list.logical_scroll_top();
            if top.offset_in_item + distance < Pixels::ZERO {
                top.offset_in_item += distance;
                list.scroll_to(top);
            } else {
                list.scroll_by(distance);
            }
            reader.space = (bottom + distance - tail.map_or(bounds.bottom(), |b| b.bottom()))
                .max(Pixels::ZERO);
            self.transcript_is_scrolled.set(true);
            cx.notify();
        }
    }

    pub(super) fn jump_to_next_boss_message(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.transcript_boss_chat_key() else { return };
        let Some(state) = self.boss_ui.states.get(&key) else { return };
        let Some(id) = self.boss_ui.chat_reading.next_below.get() else { return };
        let positions = self.boss_chat_row_positions.borrow();
        let Some(index) = self.boss_unread_group_start(&positions, state, id) else { return };
        let Some(&target) = positions.appearances.get(&id) else { return };
        let list = self.active_transcript_rows().clone();
        let start = if list.bounds_for_item(index).zip(list.bounds_for_item(target))
            .is_some_and(|(a, b)| b.top() - a.top() < list.viewport_bounds().size.height * 0.5)
        { index } else { target };
        self.boss_ui.chat_reading.waiting = None;
        self.boss_ui.chat_reading.space = Pixels::ZERO;
        self.transcript_is_scrolled.set(true);
        self.transcript_tail_recheck.set(false);
        list.scroll_to(ListOffset { item_ix: start, offset_in_item: Pixels::ZERO });
        cx.notify();
    }

    pub(super) fn update_boss_chat_reading(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.transcript_boss_chat_key() else {
            self.boss_ui.chat_reading = Default::default();
            self.send_boss_chat_viewport(None, cx);
            return;
        };
        self.index_boss_chat_rows();
        self.sync_transcript_rows();
        let Some(session) = self.transcript_session() else { return; };
        let Some(state) = self.boss_ui.states.get(&key) else { return; };
        let session_id = session.id;
        let revision = state.revision;
        let list = self.active_transcript_rows().clone();
        let viewport = list.viewport_bounds();
        if viewport.size.height <= Pixels::ZERO {
            return;
        }
        let logical = list.logical_scroll_top();
        let wheel = self.transcript_last_wheel_scroll.get();
        let reader = &self.boss_ui.chat_reading;
        let opening = reader.session != Some(session_id);
        let wheel_range = self.transcript_wheel_top.get()
            .filter(|(stamp, _, _)| Some(*stamp) == wheel)
            .map(|(_, first, last)| first..last);
        let scrollbar_input_revision = self.transcript_scrollbar.input_revision();
        let wheel_moved = wheel != reader.wheel && wheel_range.is_some();
        let scrollbar_moved = scrollbar_input_revision != reader.scrollbar_input_revision
            && logical.item_ix < list.item_count();
        let moved = !opening && (wheel_moved || scrollbar_moved);
        let top = if logical.item_ix >= list.item_count() {
            wheel_range.as_ref().map_or(logical.item_ix, |range| range.start)
        } else {
            logical.item_ix
        };
        let reading_bottom = viewport.bottom() - px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE);
        let visible = {
            let rows = self.transcript_row_kinds.borrow();
            let range = if logical.item_ix >= list.item_count() {
                wheel_range.clone().unwrap_or(0..0)
            } else {
                let end = (top..list.item_count()).take_while(|&index| {
                    list.bounds_for_item(index).is_some_and(|bounds| bounds.top() < reading_bottom - px(0.5))
                }).last().map_or(top, |index| index + 1);
                top..end
            };
            let mut appearances = range.filter_map(|index| {
                let id = self.boss_transcript_event_id(session, *rows.get(index)?)?;
                reader.appearances.contains_key(&id).then_some(id)
            });
            appearances.next().map(|first| {
                let last = appearances.next_back().unwrap_or(first);
                waku_protocol::boss_chat::ChatViewport {
                    first,
                    last,
                    at_tail: false,
                    read_position: Some(waku_protocol::boss_chat::ChatReadPosition {
                        first_unread: reader.desired,
                    }),
                }
            })
        };
        let next_below = if logical.item_ix >= list.item_count() { None } else {
            let positions = self.boss_chat_row_positions.borrow();
            let first = visible.as_ref().and_then(|v| reader.appearances.get(&v.first))
                .copied().unwrap_or(0);
            let rows = self.transcript_row_kinds.borrow();
            reader.unread.range((first, Uuid::nil())..).find_map(|&(_, id)| {
                let &index = positions.appearances.get(&id)?;
                if index <= top { return None; }
                // A gap or clipped heading at the bottom doesn't expose the reply.
                let below = list.bounds_for_item(index).is_none_or(|bounds| {
                    let gap = self.boss_chat_top_padding(key, Some(rows[index - 1]), rows[index]);
                    bounds.top() + px(gap + 20.) > reading_bottom
                });
                below.then_some(id)
            })
        };
        if reader.next_below.replace(next_below) != next_below {
            cx.notify();
        }
        let reading_changed = opening || moved || reader.revision != Some(revision);
        let old_marker = reader.marker;
        let at_tail = (!self.transcript_is_scrolled.get()
            || (self.transcript_rests_at_tail_now() == Some(true) && next_below.is_none()
                && (moved || reader.desired.is_none())))
            && !self.transcript_views.get(&session_id).is_some_and(|view| view.has_more_after)
            && reader.opening_landing.is_none();
        // At the bottom GPUI may report an offset one past the last row.
        // Keep reporting a live viewport even when there's no wheel range.
        let visible = if at_tail && let Some(tail) = state.chat_appearances.last() {
            Some(waku_protocol::boss_chat::ChatViewport {
                first: visible.map_or(tail.id, |v| v.first),
                last: tail.id,
                at_tail: true,
                read_position: Some(waku_protocol::boss_chat::ChatReadPosition {
                    first_unread: reader.desired,
                }),
            })
        } else {
            visible
        };
        if !reading_changed && !(at_tail && !reader.unread.is_empty()) {
            self.boss_ui.chat_reading.top = top;
            self.boss_ui.chat_reading.scrollbar_input_revision = scrollbar_input_revision;
            self.send_boss_chat_viewport(visible.map(|viewport| (key, viewport)), cx);
            return;
        }
        let rows = self.transcript_row_kinds.borrow();
        let crossed: HashSet<_> = if at_tail {
            reader.unread.iter().map(|&(_, id)| id).collect()
        } else if moved && top > reader.top {
            (reader.top.min(rows.len())..top.min(rows.len()))
                .filter_map(|index| self.boss_transcript_event_id(session, rows[index]))
                .filter(|id| reader.incoming.contains(id))
                .collect()
        } else {
            HashSet::new()
        };
        let desired = reader.unread.iter().find(|(_, id)| !crossed.contains(id)).map(|&(_, id)| id);
        // Catching up advances the saved read position. Keep the divider at
        // the original break until the conversation is reopened.
        let marker = old_marker.filter(|id| reader.appearances.contains_key(id)).or(desired);
        drop(rows);
        let visible = visible.map(|mut viewport| {
            viewport.read_position = Some(waku_protocol::boss_chat::ChatReadPosition {
                first_unread: desired,
            });
            (key, viewport)
        });
        self.send_boss_chat_viewport(visible, cx);
        self.boss_ui.chat_reading.session = Some(session_id);
        self.boss_ui.chat_reading.revision = Some(revision);
        self.boss_ui.chat_reading.top = top;
        self.boss_ui.chat_reading.wheel = wheel;
        self.boss_ui.chat_reading.scrollbar_input_revision = scrollbar_input_revision;
        self.boss_ui.chat_reading.desired = desired;
        let mut changed = false;
        if !crossed.is_empty() {
            self.prune_boss_unread_modal(key, &crossed);
        }
        for event in crossed {
            changed |= self.state.boss_chat_seen_events.insert(event);
            self.state.boss_chat_received_results.remove(&event);
            let reader = &mut self.boss_ui.chat_reading;
            if let Some(&index) = reader.appearances.get(&event) {
                reader.unread.remove(&(index, event));
            }
        }
        if changed {
            let _ = self.store.defer_app_state(&self.state);
        }
        if old_marker != marker {
            self.boss_ui.chat_reading.marker = marker;
            self.sync_transcript_rows();
            cx.notify();
        }
    }

    fn project_boss_chat(&self, state: &waku_protocol::boss::BossState) -> Vec<TranscriptRowKind> {
        let available: HashSet<_> = state.deliverables.iter().map(|item| item.id).collect();
        let mut represented: HashMap<_, _> = state
            .chat_events
            .iter()
            .filter_map(|event| {
                let row = match event.content {
                    EventContent::Deliverable { deliverable_id }
                        if available.contains(&deliverable_id) =>
                    {
                        TranscriptRowKind::BossChatDeliverable(event.id)
                    }
                    EventContent::Deliverable { .. } => return None,
                    _ if state.chat_timeline.events.contains(&event.id) => {
                        TranscriptRowKind::BossChatContext(event.id)
                    }
                    _ => return None,
                };
                Some((event.id, row))
            })
            .collect();
        represented.extend(state.chat_timeline.messages.iter().filter_map(|(&id, message)| {
            (!matches!(message.notice, Some(TranscriptNotice::BossOutcomeCompleted { .. })))
                .then_some((id, TranscriptRowKind::BossChatContext(id)))
        }));
        let mut projected = project_boss_chat_rows(&state.chat_appearances, &represented);
        if let Some(clear) = &state.chat_timeline.cleared
            && !represented.contains_key(&clear.id)
        {
            projected.insert(0, TranscriptRowKind::BossChatContext(clear.id));
        }
        projected
    }

    pub(super) fn boss_chat_task_count(&self) -> usize {
        let Some(workers) = self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.chat_workers.get(&key))
            .filter(|workers| !workers.is_empty())
        else {
            return 0;
        };
        self.state.sessions.iter()
            .filter(|session| {
                matches!(session.status, SessionStatus::Working | SessionStatus::Connecting)
                    && workers.contains(&session.id)
            })
            .count()
    }

    pub(super) fn boss_chat_working_since(&self) -> Option<u64> {
        let key = self.transcript_boss_chat_key()?;
        self.boss_ui.chat_working_since.get(&key).copied()
    }

    pub(super) fn append_pending_prompt_rows(
        &self,
        session_id: Uuid,
        rows: &mut Vec<TranscriptRowKind>,
    ) {
        if !self.transcript_prompt_is_sending(session_id) {
            return;
        }
        let status = rows
            .iter()
            .position(|row| *row == TranscriptRowKind::WorkingIndicator)
            .unwrap_or_else(|| {
                rows.push(TranscriptRowKind::WorkingIndicator);
                rows.len() - 1
            });
        // Boss rows come from the timeline, never the session mirror.
        let mirror = self.transcript_session().filter(|session| self.boss_chat_key_for(session).is_none());
        rows.splice(
            status..status,
            self.pending_transcript_prompts(session_id)
                .filter(|preview| self.boss_timeline_message(preview.id).is_none())
                .filter(|preview| !mirror.is_some_and(|session| {
                    session.messages.iter().any(|message| message.id == preview.id)
                }))
                .map(|message| TranscriptRowKind::PendingPrompt(message.id)),
        );
    }

    fn boss_prompt_previews(&self, session_id: Uuid) -> &[super::boss::BossChatPreview] {
        if self.boss_ui.chat_previews.is_empty() || self.transcript_session_id() != Some(session_id) {
            return &[];
        }
        self.transcript_boss_chat_key()
            .and_then(|key| self.boss_ui.chat_previews.get(&key))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn transcript_prompt_is_sending(&self, session_id: Uuid) -> bool {
        self.runtime_submission_checks.contains_key(&session_id)
            || self.employee_prompt_previews.contains_key(&session_id)
            || !self.boss_prompt_previews(session_id).is_empty()
    }

    pub(super) fn pending_transcript_prompts(
        &self,
        session_id: Uuid,
    ) -> impl Iterator<Item = &Message> {
        self.runtime_submission_checks
            .get(&session_id)
            .into_iter()
            .flat_map(|check| &check.previews)
            .chain(
                self.employee_prompt_previews
                    .get(&session_id)
                    .into_iter()
                    .flatten(),
            )
            .chain(self.boss_prompt_previews(session_id).iter().map(|preview| &preview.message))
    }

    pub(super) fn transcript_landing_id(&self, session_id: Uuid) -> Option<Uuid> {
        self.landing_operations
            .values()
            .map(|entry| &entry.operation)
            .chain(self.git_panel_operation.iter())
            .find(|op| {
                op.pending == git_panel::GitPanelPending::Landing
                    && op.transcript_session == Some(session_id)
            })
            .map(|op| op.id)
    }

    pub(super) fn pending_transcript_fingerprint(&self, session_id: Uuid) -> u64 {
        self.pending_transcript_prompts(session_id).fold(
            mix_turn_id(
                u64::from(self.transcript_prompt_is_sending(session_id)),
                self.transcript_landing_id(session_id),
            ),
            |fingerprint, message| mix(fingerprint, message.id.as_u128() as u64),
        )
    }

    pub(super) fn boss_timeline_message(&self, id: Uuid) -> Option<&Message> {
        let timeline = &self.boss_ui.states.get(&self.transcript_boss_chat_key()?)?.chat_timeline;
        timeline.messages.get(&id)
            .or_else(|| timeline.cleared.as_ref().filter(|message| message.id == id))
    }

    pub(super) fn transcript_prompt_message<'a>(
        &'a self,
        session: &'a AgentSession,
        kind: TranscriptRowKind,
    ) -> Option<&'a Message> {
        match kind {
            TranscriptRowKind::Message(index) => {
                let mirror = session.messages.get(index)?;
                let message = self.boss_chat_key_for(session)
                    .and_then(|key| self.boss_ui.states.get(&key))
                    .and_then(|state| state.chat_timeline.messages.get(&mirror.id));
                Some(message.unwrap_or(mirror))
            }
            TranscriptRowKind::BossChatContext(id) => self.boss_timeline_message(id),
            TranscriptRowKind::PendingPrompt(id) => self
                .pending_transcript_prompts(session.id)
                .find(|message| message.id == id),
            _ => None,
        }
    }

    /// The response footer's copy content and timestamp for `message_index`,
    /// cached under the row-kinds fingerprint.
    ///
    /// The row builder asks for every visible row on every frame, and
    /// [`assistant_response_footer`] walks the whole session and joins the
    /// turn's answer into a fresh `String` — far too much to redo per frame
    /// for values that only move when the fingerprint does: footers exist
    /// only for settled turns ([`assistant_response_footer_index`] returns
    /// `None` while the message streams or its turn runs), settled parts are
    /// immutable, and settling flips a turn status the fingerprint hashes.
    pub(super) fn assistant_response_footer_cached(
        &self,
        message_index: usize,
    ) -> (Option<SharedString>, Option<u64>) {
        self.refresh_transcript_row_kinds_for_frame();
        let fingerprint = self.transcript_row_kinds_fingerprint.get();
        if self.assistant_footer_fingerprint.get() != fingerprint {
            self.assistant_footer_cache.borrow_mut().clear();
            self.assistant_footer_fingerprint.set(fingerprint);
        }
        if let Some(cached) = self.assistant_footer_cache.borrow().get(&message_index) {
            return cached.clone();
        }
        let value = self.transcript_session().map_or((None, None), |session| {
            (
                assistant_response_footer(session, message_index).map(SharedString::from),
                assistant_response_footer_time(session, message_index),
            )
        });
        self.assistant_footer_cache
            .borrow_mut()
            .insert(message_index, value.clone());
        value
    }

    /// The navigation rail's turn list, rebuilt only when the row-kinds
    /// fingerprint moves.
    ///
    /// `render_transcript` needs this every frame, and extracting prompt and
    /// response snippets for every turn of a long session is far too much to
    /// redo per frame. Every input the extraction reads is settled under an
    /// unchanged [`transcript_rows_fingerprint`]: prompts are immutable once
    /// sent, a response snippet is read only after its turn stopped running,
    /// and completions, rewinds, and refolds all move the fingerprint.
    pub(super) fn navigation_turns(&self) -> Rc<Vec<TranscriptNavigationTurn>> {
        self.refresh_transcript_row_kinds_for_frame();
        let fingerprint = self.transcript_row_kinds_fingerprint.get();
        if self.transcript_navigation_turns_fingerprint.get() != fingerprint {
            let kinds = self.transcript_row_kinds.borrow();
            let mut turns =
                self.transcript_session()
                    .map(|session| {
                        if let Some(view) = self.transcript_views.get(&session.id) {
                            super::transcript_window::window_navigation_turns(session, &kinds, view)
                        } else {
                            transcript_navigation_turns(session, &kinds)
                        }
                    })
                    .unwrap_or_default();
            let view = self
                .transcript_session_id()
                .and_then(|id| self.transcript_views.get(&id));
            let base = view.map_or(0, |view| view.message_base as usize);
            let window_start = kinds
                .iter()
                .position(|kind| *kind == TranscriptRowKind::HistoryBoundary)
                .unwrap_or(0);
            if let Some(state) = self.transcript_boss_chat_key()
                .and_then(|key| self.boss_ui.states.get(&key))
            {
                // The session index also includes unloaded legacy prompts.
                // Prefer the actual row when a stream copy is materialized.
                let mut stream = Vec::new();
                for (index, kind) in kinds.iter().enumerate() {
                    let TranscriptRowKind::BossChatContext(id) = kind else { continue };
                    let Some(message) = state.chat_timeline.messages.get(id) else { continue };
                    if message.role != MessageRole::User || message.hidden { continue; }
                    let prompt = if message.visible_content().trim().is_empty() {
                        message.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
                    } else {
                        navigation_preview_snippet(&waku_protocol::model::atom_visible_text(message.visible_content()), 100)
                    };
                    stream.push(TranscriptNavigationTurn {
                        message_id: *id,
                        message_index: index,
                        row_index: Some(index),
                        prompt,
                        response: String::new(),
                    });
                }
                if !stream.is_empty() {
                    let ids: HashSet<_> = stream.iter().map(|turn| turn.message_id).collect();
                    turns.retain(|turn| !ids.contains(&turn.message_id));
                    turns.extend(stream);
                    turns.sort_by_key(|turn| turn.row_index.unwrap_or_else(|| {
                        if turn.message_index < base { window_start } else { usize::MAX }
                    }));
                }
            }
            *self.transcript_navigation_positions.borrow_mut() =
                TranscriptNavigationPositions::new(&turns, base, window_start);
            *self.transcript_navigation_turns.borrow_mut() = Rc::new(turns);
            self.transcript_navigation_turns_fingerprint
                .set(fingerprint);
        }
        self.transcript_navigation_turns.borrow().clone()
    }

    pub(super) fn active_navigation_turn(&self, scroll_top: usize, at_end: bool) -> Option<usize> {
        self.navigation_turns();
        self.transcript_navigation_positions
            .borrow()
            .active(scroll_top, at_end)
    }

    pub(super) fn active_transcript_rows(&self) -> &ListState {
        if self.transcript_anchor.get().is_some() {
            &self.anchored_transcript_rows
        } else {
            &self.transcript_rows
        }
    }

    /// Turn a tail-pinned list into an explicit scroll position before a
    /// disclosure changes the document height. Otherwise GPUI keeps the
    /// bottom edge fixed and makes the disclosure header jump upward while
    /// its newly visible content is inserted.
    pub(super) fn pin_transcript_for_disclosure(&self) {
        self.sync_transcript_rows();
        pin_disclosure_rows(
            self.active_transcript_rows(),
            self.transcript_anchor_end_space.get()
                + px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE),
        );

        self.transcript_anchor_following.set(false);
        self.transcript_is_scrolled.set(true);
        // The position above is deliberate, so a wheel scroll still waiting to
        // be classified must not re-engage following on top of it.
        self.transcript_tail_recheck.set(false);
    }

    /// Bulk-reset the transcript. Used for session/document replacement.
    pub(super) fn reset_transcript_rows(&self, count: usize) {
        self.transcript_is_scrolled.set(false);
        let boss_chat = self.transcript_boss_chat_key().is_some();
        for rows in [&self.transcript_rows, &self.anchored_transcript_rows] {
            if boss_chat {
                rows.reset_with_uniform_height(count, BOSS_CHAT_ESTIMATED_HEIGHT);
            } else {
                rows.reset(count);
            }
        }
    }

    /// Apply a local disclosure change without replacing unchanged transcript
    /// rows.
    pub(super) fn splice_transcript_rows_after_visibility_change(
        &self,
        previous_kinds: &[TranscriptRowKind],
    ) {
        self.refresh_transcript_row_kinds();
        let splice = {
            let next_kinds = self.transcript_row_kinds.borrow();
            transcript_row_splice(previous_kinds, &next_kinds)
        };
        self.splice_transcript_rows(splice);
    }

    /// Snapshot the rows currently shown for `session_id` before a local state
    /// transition changes their visibility. Synchronizing first makes the
    /// snapshot describe the active list even when several provider events
    /// arrived in the same drain pass.
    pub(super) fn snapshot_selected_transcript_rows(
        &self,
        session_id: Uuid,
    ) -> Option<Vec<TranscriptRowKind>> {
        if self.transcript_session_id() != Some(session_id) {
            return None;
        }
        self.sync_transcript_rows();
        Some(self.transcript_row_kinds.borrow().clone())
    }

    /// Reconcile a visibility change against only the list on screen.
    ///
    /// Settling a turn folds its live work and removes the working indicator,
    /// so the visible row count usually shrinks. The generic count-based sync
    /// handles a shrink with `ListState::reset`, which clears the logical
    /// scroll position and exposes row zero for one frame before the sent-row
    /// anchor is restored. An exact splice retains the unchanged measurements
    /// and GPUI's logical scroll anchor throughout the fold.
    pub(super) fn splice_active_transcript_rows_after_visibility_change(
        &self,
        previous_kinds: &[TranscriptRowKind],
    ) {
        self.refresh_transcript_row_kinds();
        let splice = {
            let next_kinds = self.transcript_row_kinds.borrow();
            transcript_row_splice(previous_kinds, &next_kinds)
        };
        if let Some((range, new_count)) = splice {
            let rows = self.active_transcript_rows();
            let start = range.start;
            rows.splice(range, new_count);
            if self.transcript_boss_chat_key().is_some() {
                update_chat_splice_measurements(rows, start, new_count);
            }
        }
    }

    pub(super) fn selected_transcript_anchor_row(&self) -> Option<usize> {
        let anchor = self.transcript_anchor.get()?;
        let selected = self.transcript_session()?;
        if selected.id != anchor.session_id {
            return None;
        }
        let session = selected;
        let message_index = session.messages.iter().position(|message| {
            message.role == MessageRole::User && message.turn_id == Some(anchor.turn_id)
        })?;
        let row = TranscriptRowKind::Message(message_index);
        self.transcript_row_kinds
            .borrow()
            .iter()
            .position(|kind| *kind == row)
    }

    pub(super) fn scroll_transcript_to_anchor(&self) -> bool {
        let Some(item_ix) = self.selected_transcript_anchor_row() else {
            return false;
        };
        self.active_transcript_rows().scroll_to(ListOffset {
            item_ix,
            offset_in_item: Pixels::ZERO,
        });
        self.transcript_is_scrolled.set(true);
        true
    }

    /// Whether the transcript's tail is on screen right now — the same test
    /// `render_transcript` runs each frame, for send-time decisions that need
    /// the answer outside render. `None` while the last row is unmeasured.
    pub(super) fn transcript_rests_at_tail_now(&self) -> Option<bool> {
        let transcript_rows = self.active_transcript_rows();
        let tail_bottom = transcript_rows
            .item_count()
            .checked_sub(1)
            .and_then(|row| transcript_rows.bounds_for_item(row))
            .map(|bounds| bounds.bottom());
        transcript_rests_at_tail(
            transcript_rows.viewport_bounds().bottom(),
            tail_bottom,
            self.transcript_anchor_end_space.get()
                + px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE),
        )
    }

    /// Whether the departing viewport shows the live turn — the state where
    /// leaving the session asks a later selection to rejoin its tail rather
    /// than the exact row the reader happened to sit on. It takes a busy
    /// session with a running turn whose rows reach the viewport; a turn row
    /// the list has not measured yet is past the rendered window, so it
    /// counts as below the viewport rather than on it.
    pub(super) fn transcript_watches_live_turn(&self) -> bool {
        let Some(session) = self.transcript_session() else {
            return false;
        };
        if !session.is_busy() {
            return false;
        }
        let Some(turn_id) = session.active_turn_id() else {
            return false;
        };
        self.refresh_transcript_row_kinds();
        let row_kinds = self.transcript_row_kinds.borrow();
        let mut live_report_ids = None;
        let Some(first_row) = row_kinds.iter().position(|row| match *row {
            TranscriptRowKind::BossTrigger(id) => live_report_ids
                .get_or_insert_with(|| {
                    session
                        .messages
                        .iter()
                        .filter(|message| message.turn_id == Some(turn_id))
                        .map(|message| message.id)
                        .collect::<HashSet<_>>()
                })
                .contains(&id),
            row => row_turn_id(session, row) == Some(turn_id),
        }) else {
            return false;
        };
        // The turn runs to the end of the list, so its first row not being
        // entirely below the viewport means some of it is on screen.
        self.active_transcript_rows()
            .item_is_below_viewport(first_row)
            == Some(false)
    }

    /// The top visible row belongs to the latest turn. A glimpse of that turn
    /// below earlier content is not enough to override the reader's preference.
    pub(super) fn transcript_watches_latest_turn(&self) -> bool {
        let Some(session) = self.transcript_session() else {
            return false;
        };
        let Some(turn) = session.turns.last() else {
            return false;
        };
        let top_row = self.active_transcript_rows().logical_scroll_top().item_ix;
        self.transcript_row_kinds
            .borrow()
            .get(top_row)
            .is_some_and(|row| row_turn_id(session, *row) == Some(turn.id))
    }

    /// The landing a session's parked scroll position asks for.
    /// `tail_while_busy` rejoins the tail only while the session is still
    /// working — one that settled in the meantime restores the parked spot.
    pub(super) fn saved_transcript_landing(&self, session_id: Uuid) -> Option<TranscriptLanding> {
        let position = self.transcript_scroll_positions.get(&session_id).copied()?;
        let busy = self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && session.is_busy());
        let landing = transcript_position_landing(position, busy);
        if matches!(landing, TranscriptLanding::Position(_))
            && (self.transcript_views.contains_key(&session_id)
                || self.state.sessions.iter().any(|session| {
                    session.id == session_id && self.boss_chat_key_for(session).is_some()
                }))
        {
            // Legacy positions use row numbers from the complete transcript.
            // A bounded page has its own row numbers and starts at the tail.
            return Some(TranscriptLanding::Tail);
        }
        Some(landing)
    }

    /// Park the transcript where a session activation should land. Runs after
    /// `reset_transcript_rows`, which leaves the bottom-aligned list on its
    /// tail. `attention` says the session held unseen state when it was
    /// selected — an unread completion or a turn waiting on the reader —
    /// which is the only reason to override the position the reader left it
    /// at.
    pub(super) fn apply_transcript_landing(&mut self, attention: bool, cx: &mut Context<Self>) {
        self.boss_ui.chat_reading = Default::default();
        let Some(session_id) = self.transcript_session_id() else {
            return;
        };
        // A deep-linked search hit owns the landing: reveal the matched
        // message rather than wherever the reader left the transcript. A
        // parked link for a different session is stale — drop it.
        if let Some(pending) = self.pending_transcript_match.take() {
            if pending.session_id == session_id && self.reveal_transcript_match(&pending, cx) {
                self.transcript_landing =
                    Some((session_id, TranscriptLanding::MatchReveal(pending)));
                return;
            }
        }
        let saved = self.saved_transcript_landing(session_id);
        let landing = if attention && (self.transcript_boss_chat_key().is_none() || saved.is_none()) {
            // Open on the last turn so the new work — or the pending
            // question — is what's on screen.
            self.last_transcript_prompt()
                .is_some()
                .then_some(TranscriptLanding::LastTurn)
                .or(saved)
        } else {
            saved
        };
        self.transcript_landing = landing.clone().map(|landing| (session_id, landing));
        if let Some(landing) = landing {
            self.scroll_to_transcript_landing(landing, cx);
        }
    }

    /// Rebuild the selected transcript after replacing its contents.
    pub(super) fn reset_transcript_after_refresh(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let following_anchor = self.transcript_anchor.get().filter(|anchor| {
            anchor.session_id == session_id && self.transcript_anchor_following.get()
        });
        let end_space = self.transcript_anchor_end_space.get();
        self.reset_visible_state();
        self.reset_transcript_rows(self.transcript_row_count());

        // A transcript replacement can arrive during startup or settlement.
        // Keep the sent prompt's padding and resolve its row in the new list.
        if let Some(anchor) = following_anchor {
            self.transcript_anchor.set(Some(anchor));
            if self.scroll_transcript_to_anchor() {
                self.transcript_anchor_end_space.set(end_space);
                self.transcript_anchor_following.set(true);
                self.transcript_landing = None;
                return;
            }
            self.transcript_anchor.set(None);
        }
        self.reapply_transcript_landing(session_id, cx);
    }

    /// Re-apply the landing activation chose after a late runtime attach or
    /// interrupt resets the rows a second time.
    pub(super) fn reapply_transcript_landing(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if self.transcript_session_id() == Some(session_id)
            && self
                .transcript_landing
                .as_ref()
                .is_some_and(|(id, _)| *id == session_id)
            && let Some((_, landing)) = self.transcript_landing.take()
        {
            self.scroll_to_transcript_landing(landing, cx);
        }
    }

    pub(super) fn scroll_to_transcript_landing(
        &mut self,
        landing: TranscriptLanding,
        cx: &mut Context<Self>,
    ) {
        match landing {
            TranscriptLanding::Position(offset) => {
                self.transcript_anchor_following.set(false);
                self.active_transcript_rows().scroll_to(offset);
                self.transcript_is_scrolled.set(true);
            }
            TranscriptLanding::EntryPosition { entry_id, offset } => {
                self.refresh_transcript_row_kinds();
                if let Some(item_ix) = self.transcript_scroll_entry_row(entry_id) {
                    self.scroll_to_transcript_landing(
                        TranscriptLanding::Position(ListOffset {
                            item_ix,
                            offset_in_item: offset,
                        }),
                        cx,
                    );
                } else {
                    self.pin_transcript_to_tail();
                }
            }
            TranscriptLanding::Tail => {
                self.pin_transcript_to_tail();
            }
            TranscriptLanding::LastTurn => {
                if let Some(message_id) = self.last_transcript_prompt() {
                    if self.navigation_turns().is_empty() {
                        self.scroll_to_transcript_landing(
                            TranscriptLanding::EntryPosition {
                                entry_id: message_id,
                                offset: Pixels::ZERO,
                            },
                            cx,
                        );
                    } else {
                        self.scroll_to_navigation_turn(message_id, cx);
                    }
                }
            }
            TranscriptLanding::MatchReveal(pending) => {
                // The message may have left the record — a rewind between
                // link and landing — in which case the tail is the honest
                // landing.
                if !self.reveal_transcript_match(&pending, cx) {
                    self.pin_transcript_to_tail();
                }
            }
        }
    }

    fn last_transcript_prompt(&self) -> Option<Uuid> {
        self.navigation_turns()
            .last()
            .map(|turn| turn.message_id)
            .or_else(|| {
                self.transcript_session()?
                    .messages
                    .iter()
                    .rev()
                    .find(|message| message.role == MessageRole::User && !message.hidden)
                    .map(|message| message.id)
            })
    }

    fn transcript_scroll_entry_row(&self, entry_id: Uuid) -> Option<usize> {
        let session = self.transcript_session()?;
        self.transcript_row_kinds.borrow().iter().position(|&kind| {
            transcript_row_entry(session, kind) == Some(entry_id)
                || matches!(kind, TranscriptRowKind::TurnBlock(index)
                    if session.transcript_blocks.get(index).is_some_and(|block|
                        block.activities.iter().any(|activity| activity.id == entry_id)))
        })
    }

    pub(super) fn transcript_scroll_entry(&self, row: usize) -> Option<Uuid> {
        let session = self.transcript_session()?;
        let kinds = self.transcript_row_kinds.borrow();
        transcript_row_entry(session, *kinds.get(row)?)
    }

    pub(super) fn update_transcript_anchor_end_space(&self, window: &Window) -> Pixels {
        let Some(anchor_row) = self.selected_transcript_anchor_row() else {
            self.transcript_anchor_end_space.set(Pixels::ZERO);
            self.transcript_anchor_following.set(false);
            return Pixels::ZERO;
        };

        let viewport_height = {
            let measured = self.active_transcript_rows().viewport_bounds().size.height;
            if measured > Pixels::ZERO {
                measured
            } else {
                // The first sent message replaces the empty state, so the list
                // has no prior bounds yet. The full window is a conservative
                // first-frame fallback that still guarantees a top anchor.
                window.viewport_size().height
            }
        };
        let transcript_rows = self.active_transcript_rows();
        let last_row = transcript_rows.item_count().checked_sub(1);
        let anchored_tail_height = last_row.and_then(|last_row| {
            let anchor = transcript_rows.bounds_for_item(anchor_row)?;
            let last = transcript_rows.bounds_for_item(last_row)?;
            Some((last.bottom() - anchor.top()).max(Pixels::ZERO))
        });
        // Tail rows report no bounds for a frame whenever they are remeasured —
        // which the stream pump does on every commit — and report none at all
        // before the anchored list's first paint. Missing bounds mean unknown,
        // not zero: a zero end space reads as "the reply filled the viewport",
        // so the render's follow branch pins the list to its end, the next
        // measured frame snaps back to the anchor, and the two alternate at
        // stream cadence for the whole turn. Let the previous end space stand
        // (the send path seeds a provisional full-viewport reservation) and
        // keep asserting the anchor straight through the unmeasured frame —
        // scroll_to is bounds-independent.
        let end_space = match anchored_tail_height {
            Some(height) => transcript_anchor_end_space(viewport_height, height),
            None => self.transcript_anchor_end_space.get(),
        };
        self.transcript_anchor_end_space.set(end_space);
        if maintain_transcript_anchor(
            transcript_rows,
            anchor_row,
            self.transcript_anchor_following.get(),
            end_space,
        ) {
            self.transcript_is_scrolled.set(true);
        }
        end_space
    }

    /// Invalidate the measurement of rows whose *content* changed, without
    /// touching the row structure.
    ///
    /// `splice` would also work, but it re-arms GPUI's whole-list measuring
    /// behaviour, so every disclosure toggle and every streamed batch would
    /// re-measure the entire transcript. `remeasure_items` invalidates just the
    /// range — and restores the reader's scroll position across the height
    /// change on its own. This is what Zed's own agent chat uses.
    pub(super) fn remeasure_transcript_rows(&self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.transcript_rows.remeasure_items(range.clone());
        if self.transcript_anchor.get().is_some() {
            self.anchored_transcript_rows.remeasure_items(range);
        }
    }

    /// Re-render rows whose content changed in place so GPUI re-measures them.
    pub(super) fn splice_transcript_rows(&self, splice: Option<(Range<usize>, usize)>) {
        let Some((range, new_count)) = splice else {
            return;
        };
        let boss_chat = self.transcript_boss_chat_key().is_some();
        let start = range.start;
        self.transcript_rows.splice(range.clone(), new_count);
        if boss_chat {
            update_chat_splice_measurements(&self.transcript_rows, start, new_count);
        }
        if self.transcript_anchor.get().is_some() {
            self.anchored_transcript_rows.splice(range, new_count);
            if boss_chat {
                update_chat_splice_measurements(&self.anchored_transcript_rows, start, new_count);
            }
        }
    }

    pub(super) fn sync_transcript_layout_width(&self, viewport_width: f32) -> bool {
        let content_width = (px(viewport_width) - px(40.0)).clamp(px(1.0), px(CONTENT_MAX_WIDTH));
        let previous = self.transcript_layout_width.replace(content_width);
        if previous > Pixels::ZERO && (previous - content_width).abs() < px(1.0) {
            return false;
        }

        // Reflow every row at the new wrap width. The row set is unchanged, so
        // this is a re-measure, not a splice.
        let count = self.active_transcript_rows().item_count();
        self.remeasure_transcript_rows(0..count);
        true
    }

    /// Keep the list's row count *and its row kinds* in sync with the
    /// transcript.
    ///
    /// The kinds cache is what tells `transcript_row` whether row `n` is a
    /// message, a reasoning block, a tool-activity cluster or a turn fold.
    /// Leaving it stale makes every row fall back to `Message(n)`, which
    /// silently drops all reasoning and activity from the transcript.
    ///
    /// Appends keep the reader's place (or the pinned tail); shrinking resets
    /// the view.
    pub(super) fn sync_transcript_rows(&self) {
        // The fold is cached; the list-state reconciliation below is not. It
        // has to run every time because `active_transcript_rows` can switch
        // lists under an unchanged transcript.
        if let Some(key) = self.transcript_boss_chat_key() {
            let fingerprint = self.scan_transcript_rows_fingerprint();
            if self.transcript_row_kinds_fingerprint.get() != Some(fingerprint) {
                let initial = self.boss_chat_row_positions.borrow().appearances.is_empty()
                    && !self.transcript_is_scrolled.get();
                self.hold_boss_viewport();
                let previous = self.transcript_row_kinds.borrow().clone();
                let list = self.active_transcript_rows();
                let old = list.logical_scroll_top();
                let anchor = previous.get(old.item_ix).copied();
                let measured = list.bounds_for_item(old.item_ix).is_some()
                    || list.max_offset_for_scrollbar().y > Pixels::ZERO;
                let count = self.refresh_transcript_row_kinds();
                if list.item_count() == previous.len() {
                    let next = self.transcript_row_kinds.borrow();
                    if let Some((range, inserted)) = transcript_row_splice(&previous, &next) {
                        self.splice_transcript_rows(Some((range, inserted)));
                        if initial {
                            self.pin_transcript_to_tail();
                        }
                        if self.transcript_is_scrolled.get()
                            && let Some(anchor) = anchor
                            && let Some(index) = next.iter().position(|row| *row == anchor)
                        {
                            // A page or divider can change the gap above the
                            // anchor. Keep its content in place even while
                            // its previous measurement is invalidated.
                            let mut offset = old.offset_in_item;
                            let before = old.item_ix.checked_sub(1).map(|i| previous[i]);
                            let after = index.checked_sub(1).map(|i| next[i]);
                            if measured && before != after
                                && matches!(
                                    anchor,
                                    TranscriptRowKind::BossChatContext(_)
                                        | TranscriptRowKind::BossChatDeliverable(_)
                                )
                            {
                                let before = self.boss_chat_top_padding(key, before, anchor);
                                let after = self.boss_chat_top_padding(key, after, anchor);
                                offset += px(after - before);
                            }
                            list.scroll_to(ListOffset {
                                item_ix: index,
                                offset_in_item: offset,
                            });
                        }
                    }
                } else if list.item_count() != count {
                    self.reset_transcript_rows(count);
                }
                return;
            }
        }
        let count = self.refresh_transcript_row_kinds();

        let transcript_rows = self.active_transcript_rows();
        let current = transcript_rows.item_count();
        if count > current {
            if self.transcript_boss_chat_key().is_some() {
                self.splice_transcript_rows(Some((current..current, count - current)));
            } else {
                transcript_rows.splice(current..current, count - current);
            }
        } else if count < current {
            self.reset_transcript_rows(count);
        }
    }

    pub(super) fn remeasure_transcript_tail(&self) {
        self.sync_transcript_rows();
        let count = self.active_transcript_rows().item_count();
        let from = count.saturating_sub(STREAM_REMEASURE_TAIL_ROWS);
        self.remeasure_transcript_rows(from..count);
    }

    pub(super) fn remeasure_transcript_block(&self, block_index: usize) {
        self.remeasure_transcript_row(TranscriptRowKind::TurnBlock(block_index));
    }

    pub(super) fn remeasure_transcript_message(&self, message_index: usize) {
        self.remeasure_transcript_row(TranscriptRowKind::Message(message_index));
    }

    pub(super) fn remeasure_changed_files(&self, turn_id: Uuid) {
        self.sync_transcript_rows();
        let target = self.transcript_session()
            .and_then(|session| response_footer_message_index(session, turn_id))
            .map(|index| TranscriptRowKind::ResponseFooter(turn_id, index))
            .or_else(|| self.transcript_row_kinds.borrow().iter().find(|kind| {
                let content = **kind;
                matches!(content, TranscriptRowKind::ResponseFooter(id, _) | TranscriptRowKind::ChangedFiles(id) if id == turn_id)
            }).copied());
        let Some(target) = target else {
            return;
        };
        self.remeasure_transcript_row(target);
    }

    pub(super) fn remeasure_transcript_row(&self, target: TranscriptRowKind) {
        self.sync_transcript_rows();
        let row = self
            .transcript_row_kinds
            .borrow()
            .iter()
            .position(|kind| *kind == target);
        if let Some(row) = row {
            self.remeasure_transcript_rows(row..row + 1);
        }
    }
}

/// Boss chat replies use a project chip in their prompt as their link context
/// when that prompt names exactly one distinct project.
pub(super) fn single_project_prompt_context(
    prompt: &str,
) -> Option<crate::model::ReferenceContext> {
    const PREFIX: &str = "[project \"";
    const PATH: &str = " (path: ";
    let mut projects = HashSet::new();
    let mut remaining = prompt;
    while let Some(start) = remaining.find(PREFIX) {
        remaining = &remaining[start + PREFIX.len()..];
        let (_, token) = remaining.split_once(PATH)?;
        let (path, suffix) = token.split_once(")]")?;
        if !path.is_empty() {
            projects.insert(std::path::PathBuf::from(path));
        }
        remaining = suffix;
    }
    if projects.len() != 1 {
        return None;
    }
    let project_root = projects.into_iter().next()?;
    project_root
        .is_absolute()
        .then_some(crate::model::ReferenceContext {
            project_root,
            worktree: None,
        })
}

// ── Shared pieces ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum TranscriptRowKind {
    /// The event ID stays stable when a history page changes event indices.
    BossChatDeliverable(Uuid),
    BossChatContext(Uuid),
    BossUnreadDivider(Uuid),
    /// The top edge of a bounded transcript window: older entries exist on
    /// the daemon but have not been paged in. Renders as a quiet load row;
    /// scrolling to it fetches the previous window.
    HistoryBoundary,
    /// The bottom edge of a window materialized mid-transcript (find
    /// reveal): newer retained entries page in behind the slice.
    FutureBoundary,
    Message(usize),
    PendingPrompt(Uuid),
    TurnBlock(usize),
    TurnFold(Uuid, usize),
    /// Actions and completion time for one settled response. This is a turn
    /// row rather than part of an assistant message so tool activity that
    /// follows the last text segment can never strand the footer mid-response.
    ResponseFooter(Uuid, usize),
    /// Immutable file stats captured between this turn's pre- and post-turn
    /// checkpoints. Responses with a footer render this inside that row; the
    /// standalone row remains for tool-only turns with nothing to copy.
    ChangedFiles(Uuid),
    /// The live turn's footer — pulsing dots plus "Working for Ns". Present
    /// from the moment the prompt lands until the turn settles, so a provider
    /// that has not produced a chunk yet still shows visible progress, and a
    /// streaming one shows it below whatever content has arrived. A settled
    /// turn's indicator is held for [`WORKING_INDICATOR_FADE_OUT`] while it
    /// fades out.
    WorkingIndicator,
    /// The "what woke this turn" marker for a boss session — a quiet row in
    /// place of the hidden employee report it stands for. The id is the
    /// anchor report's message id: the first opening report of a turn, or
    /// the first of an adjacent run accepted into an open turn.
    BossTrigger(Uuid),
    /// A queued employee's live status card — the tail row while the ticket
    /// waits on admission or a committed `startNow` works through dispatch.
    /// It reads `boss_ui`, not the session, so it is never history content
    /// and never journals.
    QueuedEmployee,
    /// A Counsel recommendation card pinned at its originating position —
    /// after the Counsel message it was proposed from. The id is the
    /// recommendation record's; content and status read live from
    /// `boss_ui.states`, so revisions and resolutions update in place while
    /// the row keeps its seat in history.
    CounselRecommendation(Uuid),
}

/// Counsel recommendation cards live at their originating position: each
/// record renders right after the Counsel message it was proposed from.
/// Records from before anchoring — or whose anchor has been compacted out
/// of the window — tail the transcript in record order, and superseded or
/// resolved records keep their seats so the advice trail stays reviewable.
pub(super) fn splice_counsel_rows(
    rows: &mut Vec<TranscriptRowKind>,
    session: &AgentSession,
    recommendations: &[waku_protocol::counsel::CounselRecommendation],
    partial: bool,
) {
    if recommendations.is_empty() {
        return;
    }
    let messages: HashMap<_, _> = session.messages.iter().enumerate()
        .map(|(index, message)| (message.id, (index, message.turn_id)))
        .collect();
    let mut message_rows = HashMap::new();
    let mut turn_ends = HashMap::new();
    for (position, row) in rows.iter().copied().enumerate() {
        if let TranscriptRowKind::Message(index) = row {
            message_rows.insert(index, position);
        }
        if let Some(turn) = row_turn_id(session, row) {
            turn_ends.insert(turn, position);
        }
    }
    let mut cards = HashMap::<usize, Vec<_>>::new();
    for record in recommendations {
        if partial && record.anchor.is_some_and(|anchor| !messages.contains_key(&anchor)) {
            continue;
        }
        let at = record.anchor.and_then(|anchor| {
            let (message, turn) = messages.get(&anchor)?;
            message_rows.get(message).copied().or_else(|| {
                // Hidden openers and folded messages may have no row of
                // their own. Keep their cards in the originating turn.
                turn.and_then(|turn| turn_ends.get(&turn).copied())
            })
        }).map_or(rows.len(), |position| position + 1);
        cards.entry(at).or_default().push(TranscriptRowKind::CounselRecommendation(record.id));
    }
    let row_count = rows.len();
    let mut merged = Vec::with_capacity(row_count + recommendations.len());
    for (index, row) in rows.drain(..).enumerate() {
        if let Some(cards) = cards.remove(&index) {
            merged.extend(cards);
        }
        merged.push(row);
    }
    if let Some(cards) = cards.remove(&row_count) {
        merged.extend(cards);
    }
    *rows = merged;
}

/// Translate a visible anchor when a retained window refreshes into full detail.
/// Row indexes are local to the old slice; message/activity ids survive rebasing.
pub(super) fn transcript_row_after_refresh(
    row: TranscriptRowKind,
    existing: &AgentSession,
    refreshed: &AgentSession,
) -> Option<TranscriptRowKind> {
    let message_index = |index: usize| {
        let id = existing.messages.get(index)?.id;
        refreshed
            .messages
            .iter()
            .position(|message| message.id == id)
    };
    Some(match row {
        TranscriptRowKind::Message(index) => TranscriptRowKind::Message(message_index(index)?),
        TranscriptRowKind::ResponseFooter(turn, index) => {
            TranscriptRowKind::ResponseFooter(turn, message_index(index)?)
        }
        TranscriptRowKind::TurnBlock(index) => {
            let id = existing
                .transcript_blocks
                .get(index)?
                .activities
                .first()?
                .id;
            TranscriptRowKind::TurnBlock(
                refreshed
                    .transcript_blocks
                    .iter()
                    .position(|block| block.activities.iter().any(|activity| activity.id == id))?,
            )
        }
        row => row,
    })
}

/// How long a settled turn's working indicator stays mounted while it fades
/// out — a jump cut under the settling fold reads as a flicker.
pub(super) const WORKING_INDICATOR_FADE_OUT: Duration = Duration::from_millis(300);

/// The fade-out state machine behind `Waku::working_indicator_fade`, lifted
/// off the entity so tests can drive the transitions. `Some(fade)` keeps the
/// ghost row appended to `next_kinds` until its window closes; `None`
/// retires it. Arming requires the *same* session's previous fold to have
/// shown the indicator (`indicator_session`), which is what keeps a session
/// switch from ghosting a row into a transcript that never had one.
pub(super) fn retain_fading_working_indicator(
    next_kinds: &mut Vec<TranscriptRowKind>,
    session_id: Option<Uuid>,
    last_turn_id: Option<Uuid>,
    indicator_session: Option<Uuid>,
    fade: Option<WorkingIndicatorFade>,
    now: Instant,
) -> Option<WorkingIndicatorFade> {
    let live = next_kinds.contains(&TranscriptRowKind::WorkingIndicator);
    if let Some(fade) = fade {
        // A fresh live turn, a session switch, or the window's end all
        // retire the fade.
        let fading = !live
            && Some(fade.session_id) == session_id
            && now.saturating_duration_since(fade.started) < WORKING_INDICATOR_FADE_OUT;
        if fading {
            next_kinds.push(TranscriptRowKind::WorkingIndicator);
            return Some(fade);
        }
        return None;
    }
    // The fold just dropped the indicator this session was showing: a turn
    // settled. Keep the row for the fade.
    let session_id = session_id?;
    if live || indicator_session != Some(session_id) {
        return None;
    }
    next_kinds.push(TranscriptRowKind::WorkingIndicator);
    Some(WorkingIndicatorFade {
        session_id,
        turn_id: last_turn_id.unwrap_or_else(Uuid::nil),
        started: now,
        removal_scheduled: false,
    })
}

/// A working indicator outliving its busy state: the row stays in the fold
/// for [`WORKING_INDICATOR_FADE_OUT`] while the renderer eases its opacity
/// to zero, then a scheduled splice retires it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct WorkingIndicatorFade {
    /// The fade belongs to one session's transcript; a session switch
    /// discards it rather than trailing a ghost row into the next view.
    pub session_id: Uuid,
    /// Keys the row's `with_animation`, so a re-armed fade starts a fresh
    /// animation clock instead of inheriting a finished one.
    pub turn_id: Uuid,
    pub started: Instant,
    /// The retiring splice is scheduled — repainting the row must not stack
    /// timers.
    pub removal_scheduled: bool,
}

/// The queued card's exit transition, mirroring
/// [`retain_fading_working_indicator`]: when a dispatch drops the card from
/// the fold, the same session's ghost row stays mounted for one
/// [`WORKING_INDICATOR_FADE_OUT`] window so the list removes it with an
/// exact splice instead of the scroll-resetting shrink. The ghost keeps the
/// card's tail seat — a working indicator that arrived with the dispatch
/// stays below it.
pub(super) fn retain_fading_queued_card(
    next_kinds: &mut Vec<TranscriptRowKind>,
    session_id: Option<Uuid>,
    card_session: Option<Uuid>,
    fade: Option<QueuedCardFade>,
    now: Instant,
) -> Option<QueuedCardFade> {
    let live = next_kinds.contains(&TranscriptRowKind::QueuedEmployee);
    if let Some(fade) = fade {
        let fading = !live
            && Some(fade.session_id) == session_id
            && now.saturating_duration_since(fade.started) < WORKING_INDICATOR_FADE_OUT;
        if fading {
            let index = next_kinds
                .iter()
                .rposition(|kind| *kind == TranscriptRowKind::WorkingIndicator)
                .filter(|index| *index == next_kinds.len() - 1)
                .unwrap_or(next_kinds.len());
            next_kinds.insert(index, TranscriptRowKind::QueuedEmployee);
            return Some(fade);
        }
        return None;
    }
    let session_id = session_id?;
    if live || card_session != Some(session_id) {
        return None;
    }
    let index = next_kinds
        .iter()
        .rposition(|kind| *kind == TranscriptRowKind::WorkingIndicator)
        .filter(|index| *index == next_kinds.len() - 1)
        .unwrap_or(next_kinds.len());
    next_kinds.insert(index, TranscriptRowKind::QueuedEmployee);
    Some(QueuedCardFade {
        session_id,
        started: now,
        removal_scheduled: false,
    })
}

/// A queued card outliving its `Queued` lifecycle — the row stays in the
/// fold for the fade window while the renderer eases it out, then a
/// scheduled splice retires it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct QueuedCardFade {
    /// The fade belongs to one session's transcript; a session switch
    /// discards it rather than trailing a ghost row into the next view.
    pub session_id: Uuid,
    pub started: Instant,
    /// The retiring splice is scheduled — repainting the row must not stack
    /// timers.
    pub removal_scheduled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TranscriptNavigationTurn {
    pub message_id: Uuid,
    pub message_index: usize,
    /// Absent until this prompt's content window is materialized.
    pub row_index: Option<usize>,
    pub prompt: String,
    pub response: String,
}

pub(super) fn transcript_navigation_turns(
    session: &AgentSession,
    row_kinds: &[TranscriptRowKind],
) -> Vec<TranscriptNavigationTurn> {
    let user_message_indexes = session
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            (message.role == MessageRole::User && !message.hidden).then_some(index)
        })
        .collect::<Vec<_>>();

    // A per-prompt `turns.iter().any()` made this O(prompts × turns); the
    // running set answers the same question in one pass.
    let running_turns: HashSet<Uuid> = session
        .turns
        .iter()
        .filter(|turn| turn.status == TurnStatus::Running)
        .map(|turn| turn.id)
        .collect();

    // Message rows keep ascending message order through folding, so one cursor
    // walk resolves every prompt's row. A `position` scan from the top per
    // turn made this quadratic over a long session.
    let mut row_cursor = 0;
    let mut turns = Vec::with_capacity(user_message_indexes.len());
    for (turn_index, message_index) in user_message_indexes.iter().copied().enumerate() {
        let Some(message) = session.messages.get(message_index) else {
            continue;
        };
        let row_index = loop {
            match row_kinds.get(row_cursor) {
                None => break None,
                Some(TranscriptRowKind::Message(row_message)) if *row_message >= message_index => {
                    break (*row_message == message_index).then_some(row_cursor);
                }
                Some(_) => row_cursor += 1,
            }
        };
        let Some(row_index) = row_index else {
            continue;
        };
        // A hidden continue prompt still ends the previous turn's preview —
        // it is the next user message even though it has no rail entry.
        let next_user_index = user_message_indexes
            .get(turn_index + 1)
            .copied()
            .unwrap_or(session.messages.len())
            .min(
                session.messages[message_index + 1..]
                    .iter()
                    .position(|candidate| candidate.role == MessageRole::User)
                    .map(|offset| message_index + 1 + offset)
                    .unwrap_or(session.messages.len()),
            );
        let turn_running = message
            .turn_id
            .is_some_and(|turn_id| running_turns.contains(&turn_id));
        let response = (!turn_running)
            .then(|| {
                session.messages[message_index + 1..next_user_index]
                    .iter()
                    .rev()
                    .find(|candidate| {
                        candidate.role == MessageRole::Assistant
                            && !candidate.content.trim().is_empty()
                    })
                    .map(|candidate| navigation_preview_snippet(&candidate.content, 240))
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        turns.push(TranscriptNavigationTurn {
            message_id: message.id,
            message_index,
            row_index: Some(row_index),
            prompt: if message.visible_content().trim().is_empty() {
                message
                    .attachments
                    .iter()
                    .map(|attachment| attachment.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                navigation_preview_snippet(
                    &waku_protocol::model::atom_visible_text(message.visible_content()),
                    100,
                )
            },
            response,
        });
    }
    turns
}

/// Cached row-to-tick projection. Unloaded prompts before the content window
/// share its top boundary; selecting one still fetches its own entry.
#[derive(Default)]
pub(super) struct TranscriptNavigationPositions {
    rows: Vec<usize>,
    indexes: Vec<usize>,
    turn_count: usize,
}

impl TranscriptNavigationPositions {
    pub(super) fn new(
        turns: &[TranscriptNavigationTurn],
        message_base: usize,
        window_start: usize,
    ) -> Self {
        let mut positions = Self {
            turn_count: turns.len(),
            ..Self::default()
        };
        for (index, turn) in turns.iter().enumerate() {
            let row = turn
                .row_index
                .or_else(|| (turn.message_index < message_base).then_some(window_start));
            if let Some(row) = row {
                if positions.rows.last() == Some(&row) {
                    // Only the most recent prompt at the window boundary
                    // can be active; keep this projection bounded by the
                    // materialized rows rather than the full history.
                    if let Some(last) = positions.indexes.last_mut() {
                        *last = index;
                    }
                } else {
                    positions.rows.push(row);
                    positions.indexes.push(index);
                }
            }
        }
        positions
    }

    pub(super) fn active(&self, scroll_top_row: usize, at_end: bool) -> Option<usize> {
        if at_end {
            return self.turn_count.checked_sub(1);
        }
        active_navigation_turn_index(&self.rows, scroll_top_row, false)
            .map(|index| self.indexes[index])
    }
}

pub(super) fn navigation_preview_snippet(content: &str, max_graphemes: usize) -> String {
    let normalized = content.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut graphemes = normalized.graphemes(true);
    let snippet = graphemes.by_ref().take(max_graphemes).collect::<String>();
    if graphemes.next().is_some() {
        format!("{snippet}…")
    } else {
        snippet
    }
}

pub(super) fn active_navigation_turn_index(
    turn_rows: &[usize],
    scroll_top_row: usize,
    at_transcript_end: bool,
) -> Option<usize> {
    if turn_rows.is_empty() {
        return None;
    }
    if at_transcript_end {
        return Some(turn_rows.len() - 1);
    }
    Some(
        turn_rows
            .partition_point(|row| *row <= scroll_top_row)
            .saturating_sub(1),
    )
}

/// GoToPreviousTurn's target: the turn boundary above the scroll top. A
/// scroll top parked exactly on a prompt steps past it to the previous
/// turn; anywhere inside a turn, the press lands on that turn's own
/// prompt first.
pub(super) fn previous_navigation_turn_index(
    turn_rows: &[usize],
    scroll_top_row: usize,
    on_turn_boundary: bool,
) -> Option<usize> {
    if turn_rows.is_empty() {
        return None;
    }
    Some(
        turn_rows
            .partition_point(|row| *row < scroll_top_row + usize::from(!on_turn_boundary))
            .saturating_sub(1),
    )
}

/// GoToNextTurn's target: the first turn boundary strictly below the
/// scroll top, or `None` past the last prompt — where the action re-pins
/// the tail instead of landing on a row.
pub(super) fn next_navigation_turn_index(
    turn_rows: &[usize],
    scroll_top_row: usize,
) -> Option<usize> {
    let target = turn_rows.partition_point(|row| *row <= scroll_top_row);
    (target < turn_rows.len()).then_some(target)
}

pub(super) fn navigation_rail_scale(
    turn_index: usize,
    emphasized_turn_index: Option<usize>,
) -> f32 {
    emphasized_turn_index.map_or(0.25, |emphasized| match turn_index.abs_diff(emphasized) {
        0 => 1.0,
        1 => 0.68,
        2 => 0.44,
        _ => 0.25,
    })
}

pub(super) fn navigation_rail_height(turn_count: usize, viewport_height: f32) -> f32 {
    (turn_count as f32 * NAVIGATION_RAIL_TURN_HEIGHT)
        .min(viewport_height * NAVIGATION_RAIL_VIEWPORT_HEIGHT_RATIO)
}

pub(super) fn navigation_rail_fade_visibility(
    offset_y: Pixels,
    max_offset: Pixels,
) -> (bool, bool) {
    let scrolled = -offset_y;
    let threshold = px(0.5);
    (scrolled > threshold, max_offset - scrolled > threshold)
}

pub(super) fn should_show_navigation_rail(
    transcript_scrollable: bool,
    turn_count: usize,
    chat_viewport_width: f32,
) -> bool {
    transcript_scrollable && turn_count >= 2 && navigation_rail_fits_width(chat_viewport_width)
}

pub(super) fn navigation_rail_fits_width(chat_viewport_width: f32) -> bool {
    let content_left = ((chat_viewport_width - CONTENT_MAX_WIDTH) / 2.0).max(20.0);
    let rail_right = NAVIGATION_RAIL_LEFT + NAVIGATION_RAIL_WIDTH;
    content_left >= rail_right + NAVIGATION_RAIL_CONTENT_GAP
}

/// A provider can split one assistant response into several ordered text
/// messages around reasoning and tool activity. The response footer belongs
/// only to the terminal text part, once the turn has settled.
pub(super) fn assistant_response_footer_index(
    session: &AgentSession,
    message_index: usize,
) -> Option<usize> {
    let message = session.messages.get(message_index)?;
    if message.role != MessageRole::Assistant || message.streaming {
        return None;
    }
    let Some(turn_id) = message.turn_id else {
        return Some(message_index);
    };
    if session
        .turns
        .iter()
        .find(|turn| turn.id == turn_id)
        .is_some_and(|turn| turn.status == TurnStatus::Running)
    {
        return None;
    }
    session.messages.iter().rposition(|candidate| {
        candidate.role == MessageRole::Assistant && candidate.turn_id == Some(turn_id)
    })
}

/// The copy content for the response footer: the turn's *visible* answer.
///
/// Everything before the trailing run of text parts hides behind the turn's
/// "Worked for X" fold, and copying must match what the transcript presents
/// as the message — interim commentary the fold hides stays out, even while
/// the fold is expanded for inspection.
pub(super) fn assistant_response_footer(
    session: &AgentSession,
    message_index: usize,
) -> Option<String> {
    if assistant_response_footer_index(session, message_index) != Some(message_index) {
        return None;
    }
    let message = &session.messages[message_index];
    let Some(turn_id) = message.turn_id else {
        return Some(message.content.clone());
    };
    let rows = turn_rows(session, turn_id);
    Some(response_footer_copy(session, &rows))
}

fn response_footer_copy(session: &AgentSession, rows: &[TranscriptRowKind]) -> String {
    rows[turn_answer_start(session, rows)..]
        .iter()
        .filter_map(|row| match *row {
            TranscriptRowKind::Message(index) => session.messages.get(index),
            _ => None,
        })
        .filter(|part| !part.content.trim().is_empty())
        .map(|part| part.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn assistant_response_footer_time(
    session: &AgentSession,
    message_index: usize,
) -> Option<u64> {
    if assistant_response_footer_index(session, message_index) != Some(message_index) {
        return None;
    }
    let message = &session.messages[message_index];
    let completed_at = message.turn_id.and_then(|turn_id| {
        session
            .turns
            .iter()
            .find(|turn| turn.id == turn_id)
            .and_then(|turn| turn.completed_at)
    });
    Some(completed_at.unwrap_or(message.created_at))
}

/// The assistant message whose content and identity back a settled turn's
/// footer row. Blank/tool-only turns have no copy action and therefore no
/// footer row.
pub(super) fn response_footer_message_index(
    session: &AgentSession,
    turn_id: Uuid,
) -> Option<usize> {
    let rows = turn_rows(session, turn_id);
    response_footer_message_index_from_rows(session, &rows)
}

pub(super) fn transcript_row_splice<T: PartialEq>(
    previous: &[T],
    next: &[T],
) -> Option<(Range<usize>, usize)> {
    let prefix = previous
        .iter()
        .zip(next)
        .take_while(|(left, right)| left == right)
        .count();
    let suffix = previous[prefix..]
        .iter()
        .rev()
        .zip(next[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let old_end = previous.len() - suffix;
    let new_count = next.len() - prefix - suffix;

    (prefix != old_end || new_count != 0).then_some((prefix..old_end, new_count))
}

pub(super) fn update_chat_splice_measurements(rows: &ListState, start: usize, inserted: usize) {
    let next = start + inserted;
    rows.set_size_hints(start..next, std::iter::repeat(Some(BOSS_CHAT_ESTIMATED_HEIGHT)));
    let count = rows.item_count();
    if next < count {
        // The first retained row now gets its gap from a different predecessor.
        rows.remeasure_items(next..next + 1);
    }
    if start > 0 {
        // Adjacent prompts share a request card. Splitting or joining them
        // changes the preceding row's height, even away from the tail.
        rows.remeasure_items(start - 1..start);
    }
}

fn pin_disclosure_rows(rows: &ListState, bottom_padding: Pixels) {
    let count = rows.item_count();
    let visible_height = rows.viewport_bounds().size.height - bottom_padding;
    if count == 0 || rows.logical_scroll_top().item_ix < count || visible_height <= Pixels::ZERO {
        return;
    }

    // GPUI reports the implicit tail as one past the last row. Walk back
    // through the measured rows that fill the viewport, excluding its inset.
    // The scrollbar maximum can be zero even when this viewport overflows.
    let mut remaining = visible_height;
    let mut end = count;
    while end > 0 {
        let start = end.saturating_sub(32);
        for (index, height) in (start..end).zip(rows.measured_heights(start..end)).rev() {
            let Some(height) = height else {
                return;
            };
            remaining -= height;
            if remaining <= Pixels::ZERO {
                rows.scroll_to(ListOffset {
                    item_ix: index,
                    offset_in_item: -remaining,
                });
                return;
            }
        }
        end = start;
    }

    // Bottom-aligned short content has leading space above the first row.
    rows.scroll_to(ListOffset {
        item_ix: 0,
        offset_in_item: -remaining,
    });
}

#[cfg(test)]
#[gpui::test]
fn disclosure_keeps_the_activity_header_at_the_same_height(cx: &mut gpui::TestAppContext) {
    type Coordinates = std::rc::Rc<std::cell::Cell<[Option<Pixels>; 2]>>;

    struct Transcript {
        rows: ListState,
        activity_height: Pixels,
        padding: Pixels,
        coordinates: Coordinates,
    }

    impl Render for Transcript {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let last = self.rows.item_count() - 1;
            let activity_height = self.activity_height;
            let coordinates = self.coordinates.clone();
            gpui::list(self.rows.clone(), move |index, _, _| {
                let height = if index == last {
                    activity_height
                } else {
                    px(30.)
                };
                let coordinates = coordinates.clone();
                gpui::div()
                    .w_full()
                    .h(height)
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                if index >= last - 1 {
                                    let mut positions = coordinates.get();
                                    positions[index - (last - 1)] = Some(bounds.top());
                                    coordinates.set(positions);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    )
                    .into_any_element()
            })
            .size_full()
            .pb(self.padding)
        }
    }

    let cx = cx.add_empty_window();
    let padding = px(transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE + 5.);
    for (scenario, count, overdraw, manually_scrolled) in [
        ("short", 2, px(2048.), false),
        ("overflowing", 20, px(2048.), false),
        (
            "overflowing with only the visible tail measured",
            20,
            Pixels::ZERO,
            false,
        ),
        ("manually scrolled", 20, px(2048.), true),
    ] {
        // With no overdraw, the bottom-aligned viewport can overflow even
        // though the measured tail alone is shorter than the full viewport.
        let rows = ListState::new(count, ListAlignment::Bottom, overdraw);
        let coordinates = Coordinates::default();
        let mut draw = |activity_height| {
            coordinates.set([None; 2]);
            cx.draw(
                gpui::point(px(0.), px(0.)),
                gpui::size(px(300.), px(200.)),
                |_, cx| {
                    cx.new(|_| Transcript {
                        rows: rows.clone(),
                        activity_height,
                        padding,
                        coordinates: coordinates.clone(),
                    })
                    .into_any_element()
                },
            );
            coordinates
                .get()
                .map(|position| position.expect("prompt and header laid out"))
        };
        let mut before = draw(px(30.));
        if manually_scrolled {
            rows.scroll_to(ListOffset {
                item_ix: count - 6,
                offset_in_item: Pixels::ZERO,
            });
            before = draw(px(30.));
        }
        assert_eq!(before[1] - before[0], px(30.), "{scenario} prompt gap");
        pin_disclosure_rows(&rows, padding);
        rows.remeasure_items(count - 1..count);
        assert_eq!(draw(px(400.)), before, "{scenario} expansion");

        pin_disclosure_rows(&rows, padding);
        rows.remeasure_items(count - 1..count);
        assert_eq!(draw(px(30.)), before, "{scenario} collapse");
    }
}

pub(super) fn transcript_anchor_end_space(
    viewport_height: Pixels,
    anchored_tail_height: Pixels,
) -> Pixels {
    (viewport_height - anchored_tail_height).max(Pixels::ZERO)
}

/// Whether the transcript needs an explicit affordance for returning to its
/// tail. A measured scroll range is required because disclosure pinning can
/// leave `is_scrolled` set after a collapse removes all overflow. The final
/// row's bounds then distinguish the tail position for both list alignments:
/// `ListScrollEvent::is_scrolled` alone stays true at the bottom of the
/// top-aligned list used while a turn is anchored.
///
/// The tail's bounds go missing for a frame whenever a stream commit
/// remeasures it — and stay missing while the reader sits far enough up the
/// transcript that the tail never paints, which is where a session landing on
/// a saved mid-history position leaves it. The measured scroll range answers
/// either way: a remeasured row keeps its height as a hint, so a reader
/// resting on the tail still sits at `scroll_max`, while a parked position
/// leaves measured content below the viewport.
pub(super) fn should_show_scroll_to_bottom(
    is_scrolled: bool,
    anchor_following: bool,
    transcript_scrollable: bool,
    viewport_bottom: Pixels,
    tail_bottom: Option<Pixels>,
    end_space: Pixels,
    scroll_top: Pixels,
    scroll_max: Pixels,
) -> bool {
    if !is_scrolled || anchor_following || !transcript_scrollable {
        return false;
    }

    !transcript_rests_at_tail(viewport_bottom, tail_bottom, end_space)
        .unwrap_or_else(|| scroll_max - scroll_top <= px(0.5))
}

/// Whether the transcript currently sits at the end of its content, or `None`
/// while the last row is unmeasured and its position is unknowable.
///
/// `None` is not `false`. The stream remeasures the tail on every commit, so a
/// wheel scroll can easily settle on a frame that cannot answer; a caller
/// waiting to re-engage tail following has to ask again rather than conclude
/// the reader stopped short of the tail.
pub(super) fn transcript_rests_at_tail(
    viewport_bottom: Pixels,
    tail_bottom: Option<Pixels>,
    end_space: Pixels,
) -> Option<bool> {
    Some(tail_bottom? + end_space <= viewport_bottom + px(0.5))
}

pub(super) fn maintain_transcript_anchor(
    transcript_rows: &ListState,
    anchor_row: usize,
    anchor_following: bool,
    end_space: Pixels,
) -> bool {
    if !anchor_following || end_space <= Pixels::ZERO {
        return false;
    }

    // A bottom-aligned GPUI list represents its pinned tail as no logical
    // scroll offset. While a response row is being remeasured, the retained
    // end spacer and the newly expanded content briefly overflow together;
    // without an explicit item offset that overflow is taken from the top of
    // the user row. Reassert the turn anchor in the same layout pass.
    transcript_rows.scroll_to(ListOffset {
        item_ix: anchor_row,
        offset_in_item: Pixels::ZERO,
    });
    true
}

/// Whether landing on the tail should re-engage turn following.
///
/// While the anchor still reserves end space, following means holding the
/// sent prompt at the viewport top — re-arming it there snaps a reader who
/// just scrolled to the bottom back up the transcript. Once the end space
/// has collapsed the flag only drives the tail pin, so rejoining can re-arm
/// it. The tail itself is held either way by the past-the-end offset
/// `scroll_to_end` parks.
pub(super) fn tail_rejoin_follows_anchor(anchored: bool, end_space: Pixels) -> bool {
    anchored && end_space <= Pixels::ZERO
}

/// Whether a send holds the reader's scroll position instead of jumping to
/// the new message. Seeing the latest turn or the measured tail overrides the
/// preference. When virtualization or remeasurement leaves both unknown,
/// retain a reader's explicit scroll position.
pub(super) fn send_holds_transcript_position(
    keep_scroll_on_send: bool,
    rests_at_tail: Option<bool>,
    reader_scrolled: bool,
    watches_latest_turn: bool,
) -> bool {
    keep_scroll_on_send
        && !watches_latest_turn
        && rests_at_tail.map_or(reader_scrolled, |at_tail| !at_tail)
}

pub(super) const ACTIVITY_IMAGE_WIDTH: f32 = 300.0;
pub(super) const ACTIVITY_IMAGE_HEIGHT: f32 = 200.0;

/// Interleave live turn blocks at the exact message boundary where their
/// provider events arrived. `anchors[n] == 2` means block `n` renders after
/// messages 0 and 1, before message 2.
pub(super) fn transcript_row_kinds(
    message_count: usize,
    anchors: &[usize],
) -> Vec<TranscriptRowKind> {
    let mut blocks_after = vec![Vec::new(); message_count + 1];
    for (block_index, anchor) in anchors.iter().copied().enumerate() {
        blocks_after[anchor.min(message_count)].push(block_index);
    }
    let mut rows = Vec::with_capacity(message_count + anchors.len());
    rows.extend(
        blocks_after[0]
            .iter()
            .copied()
            .map(TranscriptRowKind::TurnBlock),
    );
    for message_index in 0..message_count {
        rows.push(TranscriptRowKind::Message(message_index));
        rows.extend(
            blocks_after[message_index + 1]
                .iter()
                .copied()
                .map(TranscriptRowKind::TurnBlock),
        );
    }
    rows
}

/// Fingerprint of structural fields in [`folded_transcript_rows_with_visibility`], so a frame
/// can tell a settled transcript from a changed one without refolding it.
///
/// Keep this in step with that function and with [`row_turn_id`]. A field they
/// consult but this one misses leaves the cached rows stale, and stale rows
/// fall back to `Message(n)` — silently dropping every reasoning block and tool
/// activity from the transcript. Cheap mixing, not a real hash: this runs on
/// the frame path, and the values it folds in are already well distributed.
pub(super) fn transcript_rows_fingerprint(
    session: &AgentSession,
    expanded_turns: &HashSet<Uuid>,
    pending_turn: Option<Uuid>,
) -> u64 {
    let mut hash = mix_uuid(EMPTY_TRANSCRIPT_FINGERPRINT, session.id);

    // The pending changed-files card's turn lives in the caller's capture
    // queues and send queue, not the fold — a capture landing or a send
    // queueing behind one must move the fingerprint or the card would
    // appear and fill in a fold late.
    hash = mix_turn_id(hash, pending_turn);

    // The working indicator row exists only while the session is busy, and a
    // driver error can drop the busy status without touching any turn — the
    // turn statuses below would hold still while the rows moved.
    hash = mix(hash, session.status.is_busy() as u64);

    hash = mix(hash, session.messages.len() as u64);
    for message in &session.messages {
        hash = mix(hash, message.role as u64);
        hash = mix(hash, message.hidden as u64);
        hash = mix(hash, message.notice.is_some() as u64);
        if message.role == MessageRole::System && message.turn_id.is_none() {
            hash = mix_uuid(hash, message.id);
            hash = mix(hash, message.created_at);
            hash = mix(
                hash,
                matches!(message.notice, Some(TranscriptNotice::Landed { .. })) as u64,
            );
        }
        // A report trigger arriving moves rows: the marker appears where the
        // hidden prompt sat.
        hash = mix(hash, message.report_trigger.is_some() as u64);
        hash = mix(hash, message.reference_context.is_some() as u64);
        hash = mix_turn_id(hash, message.turn_id);
        // The fold counts a blank text part as work, so a part crossing that
        // line moves rows. `trim` stops at the first non-space character, so
        // this stays a per-message constant on the frame path.
        hash = mix(hash, message.content.trim().is_empty() as u64);
    }

    hash = mix(hash, session.transcript_blocks.len() as u64);
    for block in &session.transcript_blocks {
        // An in-flight activity block re-anchors itself, so the anchor has to
        // be folded in rather than assumed fixed at insertion.
        hash = mix(hash, block.after_message as u64);
        hash = mix_turn_id(hash, block.turn_id);
    }

    // A parked steer shares its queue entry's id with a preview message;
    // queue membership moves that message's row to the transcript's end.
    hash = mix(hash, session.queued_messages.len() as u64);
    for queued in &session.queued_messages {
        hash = mix_uuid(hash, queued.id);
    }

    hash = mix(hash, session.turns.len() as u64);
    for turn in &session.turns {
        hash = mix_uuid(hash, turn.id);
        hash = mix(hash, turn.started_at);
        hash = mix(hash, turn.status as u64);
        hash = mix(
            hash,
            turn.checkpoint.as_ref().is_some_and(|checkpoint| {
                checkpoint.status == CheckpointStatus::Ready && !checkpoint.files.is_empty()
            }) as u64,
        );
    }

    // A set has no stable iteration order, so combine its members with an
    // order-independent sum instead of folding them in sequence.
    let expanded = expanded_turns.iter().fold(0u64, |combined, turn_id| {
        combined.wrapping_add(mix_uuid(EMPTY_TRANSCRIPT_FINGERPRINT, *turn_id))
    });
    mix(mix(hash, expanded_turns.len() as u64), expanded)
}

/// The fingerprint of "no session selected", and the seed everything else
/// mixes its session id into.
pub(super) const EMPTY_TRANSCRIPT_FINGERPRINT: u64 = 0xcbf2_9ce4_8422_2325;

const FINGERPRINT_PRIME: u64 = 0x0000_0100_0000_01b3;

pub(super) fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(FINGERPRINT_PRIME)
}

pub(super) fn mix_uuid(hash: u64, id: Uuid) -> u64 {
    let bits = id.as_u128();
    mix(mix(hash, bits as u64), (bits >> 64) as u64)
}

fn mix_turn_id(hash: u64, turn_id: Option<Uuid>) -> u64 {
    match turn_id {
        Some(turn_id) => mix_uuid(hash, turn_id),
        None => mix(hash, u64::MAX),
    }
}

fn raw_transcript_row_kinds(session: &AgentSession) -> Vec<TranscriptRowKind> {
    let anchors = session
        .transcript_blocks
        .iter()
        .map(|block| block.after_message)
        .collect::<Vec<_>>();
    transcript_row_kinds(session.messages.len(), &anchors)
}

fn response_rows_by_turn(
    session: &AgentSession,
    raw_rows: impl IntoIterator<Item = TranscriptRowKind>,
) -> HashMap<Uuid, Vec<TranscriptRowKind>> {
    // Bucket every turn's rows in one pass: the owner of a row is the turn
    // id its assistant message or block already carries, and `raw_rows`
    // order is the transcript order `turn_rows` reproduces. Rebuilding each
    // turn's list with a full scan instead made the fold O(turns × rows) on
    // the render thread.
    let mut rows_by_turn: HashMap<Uuid, Vec<TranscriptRowKind>> = HashMap::new();
    for row in raw_rows {
        if let Some(turn_id) = response_row_turn_id(session, row) {
            rows_by_turn.entry(turn_id).or_default().push(row);
        }
    }
    rows_by_turn
}

pub(super) fn activity_visible(
    activity: &ActivityItem,
    visibility: ToolCallVisibility,
    running_turn: bool,
) -> bool {
    if activity.failed
        || activity.kind == ActivityKind::Plan
        || is_standalone_transcript_activity(activity)
    {
        return true;
    }
    match visibility {
        ToolCallVisibility::ShowAll => true,
        ToolCallVisibility::HideSuccessful => !activity.complete || activity.reasoning.is_some(),
        ToolCallVisibility::HideAll => activity.reasoning.is_some() && !running_turn,
        ToolCallVisibility::Zen => false,
    }
}

pub(super) fn transcript_activity_visibility_fingerprint(
    session: &AgentSession,
    visibility: ToolCallVisibility,
) -> u64 {
    transcript_activity_fingerprint(session, visibility, false)
}

fn transcript_activity_fingerprint(
    session: &AgentSession,
    visibility: ToolCallVisibility,
    boss_chat: bool,
) -> u64 {
    let active = session.active_turn_id();
    session
        .transcript_blocks
        .iter()
        .fold(visibility as u64, |hash, block| {
            let running = active.is_some() && block.turn_id == active;
            let mut visible = false;
            let mut standalone = false;
            let mut failures = 0;
            let mut live_standalone = false;
            for item in &block.activities {
                if !transcript_activity_allowed(item, boss_chat) {
                    // The live lane still uses the unfiltered block to anchor its row.
                    live_standalone |= running;
                    continue;
                }
                visible |= !visible && activity_visible(item, visibility, running);
                standalone |= !standalone && is_standalone_transcript_activity(item);
                failures += u64::from(item.failed);
            }
            mix(
                hash,
                (failures << 3)
                    | (u64::from(live_standalone) << 2)
                    | (u64::from(standalone) << 1)
                    | u64::from(visible),
            )
        })
}

#[cfg(test)]
pub(super) fn folded_transcript_row_kinds(
    session: &AgentSession,
    expanded_turns: &HashSet<Uuid>,
    pending_turn: Option<Uuid>,
) -> Vec<TranscriptRowKind> {
    folded_transcript_rows_with_visibility(
        session,
        expanded_turns,
        pending_turn,
        ToolCallVisibility::ShowAll,
        None,
    )
}

pub(super) fn folded_transcript_rows_with_visibility(
    session: &AgentSession,
    expanded_turns: &HashSet<Uuid>,
    pending_turn: Option<Uuid>,
    visibility: ToolCallVisibility,
    landing: Option<Uuid>,
) -> Vec<TranscriptRowKind> {
    fold_transcript_rows(
        session,
        expanded_turns,
        pending_turn,
        visibility,
        false,
        landing,
    )
}

/// A settled turn presents its answer — the trailing run of assistant text —
/// under a single work summary row standing in for everything that came
/// before it: reasoning, tool activity and interim commentary alike.
///
/// That summary belongs at the *top* of the turn, where the work began. It
/// used to be anchored at the first row it hid, which left it stranded mid-turn
/// whenever the agent thought before it spoke — a divider reading "Worked for
/// 19 seconds" with more work listed below it, as if the response had been cut
/// in half. Expanding it restores the turn's full order in place.
///
/// Every field this reads is fingerprinted by [`transcript_rows_fingerprint`] and [`transcript_activity_fingerprint`]
/// so frames can skip the fold; consult a new one and that must learn it too.
pub(super) fn fold_transcript_rows(
    session: &AgentSession,
    expanded_turns: &HashSet<Uuid>,
    pending_turn: Option<Uuid>,
    visibility: ToolCallVisibility,
    boss_chat: bool,
    landing: Option<Uuid>,
) -> Vec<TranscriptRowKind> {
    let allowed = |item: &&ActivityItem| transcript_activity_allowed(item, boss_chat);
    let raw_rows = raw_transcript_row_kinds(session);
    let active = session.active_turn_id();
    let zen_messages =
        (visibility == ToolCallVisibility::Zen).then(|| zen_answer_messages(session, &raw_rows));
    let rows_by_turn = response_rows_by_turn(session, raw_rows.iter().copied());
    let mut hidden_rows = HashSet::new();
    let mut fold_anchors = HashMap::new();
    let mut response_footers = HashMap::new();

    for turn in &session.turns {
        if turn.status == TurnStatus::Running {
            continue;
        }
        let turn_rows = rows_by_turn.get(&turn.id).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(message_index) = response_footer_message_index_from_rows(session, turn_rows) {
            response_footers.insert(turn.id, message_index);
        }
        if visibility == ToolCallVisibility::Zen {
            continue;
        }
        let hidden: Vec<TranscriptRowKind> = turn_rows[..turn_answer_start(session, turn_rows)]
            .iter()
            .copied()
            .filter(|row| {
                if let TranscriptRowKind::Message(index) = *row {
                    return session.messages[index].notice.is_none();
                }
                let TranscriptRowKind::TurnBlock(index) = row else {
                    return true;
                };
                let Some(block) = session.transcript_blocks.get(*index) else {
                    return true;
                };
                block
                    .activities
                    .iter()
                    .filter(allowed)
                    .any(|item| activity_visible(item, visibility, false))
                    && !block
                        .activities
                        .iter()
                        .filter(allowed)
                        .any(is_standalone_transcript_activity)
            })
            .collect();
        let Some(anchor) = hidden.first().copied() else {
            continue;
        };
        let failures = hidden
            .iter()
            .filter_map(|row| match row {
                TranscriptRowKind::TurnBlock(index) => session.transcript_blocks.get(*index),
                _ => None,
            })
            .flat_map(|block| &block.activities)
            .filter(allowed)
            .filter(|item| item.failed)
            .count();
        fold_anchors.insert(anchor, (turn.id, failures));
        hidden_rows.extend(hidden);
    }

    let mut rows = Vec::with_capacity(raw_rows.len() + fold_anchors.len() + 1);
    // Turn boundaries the marker pipeline already claimed: every opening
    // report of a turn collapses into the first one's row, and an accepted
    // steer run shares one row only while no boss output separates it.
    let mut opened_trigger_turns = HashSet::new();
    let mut trigger_turns = HashMap::new();
    let mut steer_run_open = false;
    let opening_finish_turns = session
        .messages
        .iter()
        .filter(|message| is_opening_finish(message))
        .filter_map(|message| message.turn_id)
        .collect::<HashSet<_>>();
    // A steer parked behind a live turn keeps a preview — a user message
    // carrying the queue entry's id. Its row leaves the message flow and
    // trails the working indicator at the transcript's end instead.
    let queued_ids: HashSet<Uuid> = session
        .queued_messages
        .iter()
        .map(|queued| queued.id)
        .collect();
    let mut pending_steer_rows = Vec::new();
    // Landing can race both the final response and a page containing the
    // whole turn. Keep the receipt behind turns already underway, but never
    // push it past a later prompt. Timestamps have second precision, so on
    // ties preserve transcript order unless the turn has already appeared.
    let mut previous_turn = None;
    let mut receipts = std::collections::VecDeque::new();
    let mut turn_starts = None;
    for row in raw_rows {
        if let TranscriptRowKind::Message(index) = row {
            let message = &session.messages[index];
            if !message.hidden
                && message.role == MessageRole::System
                && message.turn_id.is_none()
                && (Some(message.id) == landing
                    || matches!(message.notice, Some(TranscriptNotice::Landed { .. })))
            {
                receipts.push_back((message.created_at, row));
                continue;
            }
        }
        let turn = row_turn_id(session, row);
        if !receipts.is_empty() && (turn.is_none() || turn != previous_turn) {
            let start = turn.and_then(|id| {
                turn_starts
                    .get_or_insert_with(|| {
                        session
                            .turns
                            .iter()
                            .map(|t| (t.id, t.started_at))
                            .collect::<HashMap<_, _>>()
                    })
                    .get(&id)
                    .copied()
            });
            while let Some(&(created, receipt)) = receipts.front() {
                if start.is_some_and(|time| time < created) {
                    break;
                }
                rows.push(receipt);
                receipts.pop_front();
            }
        }
        previous_turn = turn;
        // A hidden prompt stays in `session.messages` so every client's
        // projection names the same ids — it just renders no row. An
        // employee report's hidden prompt is the exception: its trigger
        // record renders as the turn's wake marker.
        if let TranscriptRowKind::Message(message_index) = row
            && let Some(message) = session.messages.get(message_index)
            && message.hidden
        {
            match message
                .report_trigger
                .as_ref()
                .filter(|trigger| trigger.kind != crate::model::ReportTriggerKind::PlanFinalized)
                .map(|trigger| trigger.boundary)
            {
                Some(crate::model::ReportTriggerBoundary::Opening) => {
                    if opened_trigger_turns.insert(message.turn_id.unwrap_or(message.id)) {
                        rows.push(TranscriptRowKind::BossTrigger(message.id));
                        trigger_turns.insert(message.id, message.turn_id);
                    }
                    steer_run_open = false;
                }
                Some(crate::model::ReportTriggerBoundary::Steer) => {
                    // A finish delivered while this turn is already running
                    // belongs to the opening completion burst for that turn.
                    // Keep its event in the first disclosure instead of
                    // leaving a lone opening finish beside a later steer group.
                    if is_steer_finish_in_opening_burst(message, &opening_finish_turns) {
                        continue;
                    }
                    if !steer_run_open {
                        rows.push(TranscriptRowKind::BossTrigger(message.id));
                        trigger_turns.insert(message.id, message.turn_id);
                        steer_run_open = true;
                    }
                }
                // A hidden message that never renders sits invisible between
                // two accepted reports — the run still reads adjacent.
                None => {}
            }
            continue;
        }
        steer_run_open = false;
        if let TranscriptRowKind::Message(message_index) = row
            && session
                .messages
                .get(message_index)
                .is_some_and(|message| queued_ids.contains(&message.id))
        {
            pending_steer_rows.push(row);
            continue;
        }
        if let Some((turn_id, failures)) = fold_anchors.get(&row).copied() {
            rows.push(TranscriptRowKind::TurnFold(turn_id, failures));
        }
        let expanded = turn.is_some_and(|turn_id| expanded_turns.contains(&turn_id));
        if expanded || !hidden_rows.contains(&row) {
            let visible = match row {
                TranscriptRowKind::TurnBlock(index) => {
                    let block = &session.transcript_blocks[index];
                    block.activities.iter().filter(allowed).any(|item| {
                        activity_visible(
                            item,
                            visibility,
                            active.is_some() && active == block.turn_id,
                        )
                    })
                }
                TranscriptRowKind::Message(index) => zen_messages.as_ref().is_none_or(|answers| {
                    let message = &session.messages[index];
                    message.role != MessageRole::Assistant
                        || message.notice.is_some()
                        || answers.contains(&index)
                }),
                _ => true,
            };
            if visible {
                rows.push(row);
            }
        }
    }
    rows.extend(receipts.into_iter().map(|(_, row)| row));
    // A busy session with a live turn closes with the working indicator. The
    // busy check matters on its own: a driver error can fail the session while
    // its turn is still marked running, and "Working" over a failure misleads.
    if session.status.is_busy() && session.active_turn_id().is_some() {
        rows.push(TranscriptRowKind::WorkingIndicator);
    }
    // Pending steers close the transcript, stacked in the order they parked.
    rows.extend(pending_steer_rows);
    let folded_row_turn = |row| match row {
        // A report row carries a message id, so the general lookup would
        // scan the transcript for every marker in these full-row passes.
        TranscriptRowKind::BossTrigger(id) => trigger_turns.get(&id).copied().flatten(),
        row => row_turn_id(session, row),
    };

    // A response with copyable assistant text renders its file summary inside
    // the footer row. Only turns without a footer need a standalone row;
    // derive its insertion point from the already-folded rows so it lands
    // after the visible `Worked for …` disclosure and before the next prompt.
    // A turn the caller marks pending counts too: its card renders in a
    // pending state to explain the queued send waiting on the capture.
    let changed_turns = session
        .turns
        .iter()
        .filter(|turn| {
            turn.status != TurnStatus::Running
                && (turn.checkpoint.as_ref().is_some_and(|checkpoint| {
                    checkpoint.status == CheckpointStatus::Ready && !checkpoint.files.is_empty()
                }) || Some(turn.id) == pending_turn)
                && !response_footers.contains_key(&turn.id)
        })
        .map(|turn| turn.id)
        .collect::<HashSet<_>>();
    if !changed_turns.is_empty() {
        let mut last_row_by_turn = HashMap::new();
        for (index, row) in rows.iter().copied().enumerate() {
            if let Some(turn_id) = folded_row_turn(row)
                && changed_turns.contains(&turn_id)
            {
                last_row_by_turn.insert(turn_id, index);
            }
        }
        let changed_after_row = last_row_by_turn
            .into_iter()
            .map(|(turn_id, index)| (index, turn_id))
            .collect::<HashMap<_, _>>();
        let mut with_changes = Vec::with_capacity(rows.len() + changed_after_row.len());
        for (index, row) in rows.into_iter().enumerate() {
            with_changes.push(row);
            if let Some(turn_id) = changed_after_row.get(&index).copied() {
                with_changes.push(TranscriptRowKind::ChangedFiles(turn_id));
            }
        }
        rows = with_changes;
    }

    // Footer actions belong to the response as a whole, not to whichever text
    // message happened to arrive last. Insert one after the turn's final
    // visible row, which may be answer text, tool activity, or a collapsed work
    // disclosure. The message index supplies stable copy/fork identity without
    // deciding the footer's position.
    if !response_footers.is_empty() {
        let mut last_row_by_turn = HashMap::new();
        for (index, row) in rows.iter().copied().enumerate() {
            if let Some(turn_id) = folded_row_turn(row)
                && response_footers.contains_key(&turn_id)
            {
                last_row_by_turn.insert(turn_id, index);
            }
        }
        let footer_after_row = last_row_by_turn
            .into_iter()
            .filter_map(|(turn_id, index)| {
                response_footers
                    .get(&turn_id)
                    .copied()
                    .map(|message_index| (index, (turn_id, message_index)))
            })
            .collect::<HashMap<_, _>>();
        let mut with_footers = Vec::with_capacity(rows.len() + footer_after_row.len());
        for (index, row) in rows.into_iter().enumerate() {
            with_footers.push(row);
            if let Some((turn_id, message_index)) = footer_after_row.get(&index).copied() {
                with_footers.push(TranscriptRowKind::ResponseFooter(turn_id, message_index));
            }
        }
        rows = with_footers;
    }

    rows
}

/// Keep the final text burst of each settled segment. Accepted user messages
/// end a segment even when both segments share the same provider turn ID.
fn zen_answer_messages(session: &AgentSession, rows: &[TranscriptRowKind]) -> HashSet<usize> {
    let queued: HashSet<_> = session
        .queued_messages
        .iter()
        .map(|message| message.id)
        .collect();
    let mut answers = HashSet::new();
    let mut segment = Vec::new();
    let mut current_turn = None;
    let active = session.active_turn_id();
    let mut flush = |segment: &mut Vec<TranscriptRowKind>| {
        let start = turn_answer_start(session, segment);
        answers.extend(segment.drain(start..).filter_map(|row| match row {
            TranscriptRowKind::Message(index) => Some(index),
            _ => None,
        }));
        segment.clear();
    };

    for &row in rows {
        let message = if let TranscriptRowKind::Message(index) = row {
            let message = &session.messages[index];
            if message.hidden
                || queued.contains(&message.id)
                || (message.role != MessageRole::User
                    && (message.role != MessageRole::Assistant || message.notice.is_some()))
            {
                continue;
            }
            Some(message)
        } else {
            None
        };
        let turn = row_turn_id(session, row);
        if current_turn != turn {
            if current_turn.is_some() && current_turn == active {
                segment.clear();
            } else {
                flush(&mut segment);
            }
            current_turn = turn;
        }
        if message.is_some_and(|message| message.role == MessageRole::User) {
            flush(&mut segment);
            continue;
        }
        segment.push(row);
    }
    if active.is_none() || current_turn != active {
        flush(&mut segment);
    }
    answers
}

pub(super) fn transcript_activity_allowed(activity: &ActivityItem, boss_chat: bool) -> bool {
    !boss_chat
        || !(crate::model::is_context_compaction(activity)
            || activity.tool_name.as_deref() == Some(crate::model::BOSS_SUMMON_TOOL_NAME))
}

fn is_standalone_transcript_activity(activity: &ActivityItem) -> bool {
    is_boss_transcript_card(activity)
        || crate::model::is_context_compaction(activity)
        || is_ask_user_question(activity)
}

fn is_boss_transcript_card(activity: &crate::model::ActivityItem) -> bool {
    matches!(
        activity.tool_name.as_deref(),
        Some(crate::model::BOSS_SUMMON_TOOL_NAME) | Some(crate::model::MEMORY_RECORD_TOOL_NAME)
    )
}

/// The rows the turn *produced*, in transcript order: its assistant text parts
/// merged with its blocks at their anchors, exactly the turn's subsequence of
/// [`transcript_row_kinds`]. The user's prompt opens a turn and carries its id,
/// but it is the heading the fold sits under, never part of what folds away —
/// so it is not one of the turn's rows.
///
/// Both the fold and the response footer's copy content derive from this, so
/// what gets copied is by construction what the fold leaves visible.
fn turn_rows(session: &AgentSession, turn_id: Uuid) -> Vec<TranscriptRowKind> {
    let message_count = session.messages.len();
    // A block with (clamped) anchor `n` renders before message `n`, and blocks
    // sharing an anchor keep their insertion order — the stable sort mirrors
    // the bucket traversal in `transcript_row_kinds`.
    let mut blocks = session
        .transcript_blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.turn_id == Some(turn_id))
        .map(|(block_index, block)| (block.after_message.min(message_count), block_index))
        .collect::<Vec<_>>();
    blocks.sort_by_key(|(anchor, _)| *anchor);
    let mut blocks = blocks.into_iter().peekable();

    let mut rows = Vec::new();
    for (message_index, message) in session.messages.iter().enumerate() {
        while let Some((_, block_index)) = blocks.next_if(|(anchor, _)| *anchor <= message_index) {
            rows.push(TranscriptRowKind::TurnBlock(block_index));
        }
        if message.role == MessageRole::Assistant && message.turn_id == Some(turn_id) {
            rows.push(TranscriptRowKind::Message(message_index));
        }
    }
    rows.extend(blocks.map(|(_, block_index)| TranscriptRowKind::TurnBlock(block_index)));
    rows
}

fn response_footer_message_index_from_rows(
    session: &AgentSession,
    turn_rows: &[TranscriptRowKind],
) -> Option<usize> {
    let message_index = turn_rows.iter().rev().find_map(|row| match *row {
        TranscriptRowKind::Message(message_index) => Some(message_index),
        TranscriptRowKind::TurnBlock(_)
        | TranscriptRowKind::TurnFold(..)
        | TranscriptRowKind::ResponseFooter(_, _)
        | TranscriptRowKind::ChangedFiles(_)
        | TranscriptRowKind::WorkingIndicator
        | TranscriptRowKind::BossTrigger(_)
        | TranscriptRowKind::BossChatDeliverable(_)
        | TranscriptRowKind::BossChatContext(_)
        | TranscriptRowKind::BossUnreadDivider(_)
        | TranscriptRowKind::HistoryBoundary
        | TranscriptRowKind::FutureBoundary
        | TranscriptRowKind::PendingPrompt(_)
        | TranscriptRowKind::QueuedEmployee
        | TranscriptRowKind::CounselRecommendation(_) => None,
    })?;
    let message = session.messages.get(message_index)?;
    if message.streaming {
        return None;
    }
    turn_rows
        .iter()
        .filter_map(|row| match *row {
            TranscriptRowKind::Message(message_index) => session.messages.get(message_index),
            TranscriptRowKind::TurnBlock(_)
            | TranscriptRowKind::TurnFold(..)
            | TranscriptRowKind::ResponseFooter(_, _)
            | TranscriptRowKind::ChangedFiles(_)
            | TranscriptRowKind::WorkingIndicator
            | TranscriptRowKind::BossTrigger(_)
            | TranscriptRowKind::BossChatDeliverable(_)
            | TranscriptRowKind::BossChatContext(_)
            | TranscriptRowKind::BossUnreadDivider(_)
            | TranscriptRowKind::HistoryBoundary
            | TranscriptRowKind::FutureBoundary
            | TranscriptRowKind::PendingPrompt(_)
            | TranscriptRowKind::QueuedEmployee
            | TranscriptRowKind::CounselRecommendation(_) => None,
        })
        .any(|message| !message.content.trim().is_empty())
        .then_some(message_index)
}

/// Where the turn's answer begins within its own rows: the trailing run of
/// assistant text parts. Everything before that is work and folds.
///
/// A blank part renders nothing, so it counts as work rather than extending the
/// run backwards over the reasoning and tool calls between it and the answer.
/// A turn that produced no text at all — interrupted, or pure tool output — has
/// no answer, and all of it folds.
fn turn_answer_start(session: &AgentSession, turn_rows: &[TranscriptRowKind]) -> usize {
    let is_answer_text = |row: &TranscriptRowKind| match *row {
        TranscriptRowKind::Message(message_index) => session
            .messages
            .get(message_index)
            .is_some_and(|message| !message.content.trim().is_empty()),
        TranscriptRowKind::TurnBlock(_)
        | TranscriptRowKind::TurnFold(..)
        | TranscriptRowKind::ResponseFooter(_, _)
        | TranscriptRowKind::ChangedFiles(_)
        | TranscriptRowKind::WorkingIndicator
        | TranscriptRowKind::BossTrigger(_)
        | TranscriptRowKind::BossChatDeliverable(_)
        | TranscriptRowKind::BossChatContext(_)
        | TranscriptRowKind::BossUnreadDivider(_)
        | TranscriptRowKind::HistoryBoundary
        | TranscriptRowKind::FutureBoundary
        | TranscriptRowKind::PendingPrompt(_)
        | TranscriptRowKind::QueuedEmployee
        | TranscriptRowKind::CounselRecommendation(_) => false,
    };
    let Some(last_text) = turn_rows.iter().rposition(is_answer_text) else {
        return turn_rows.len();
    };
    turn_rows[..last_text]
        .iter()
        .rposition(|row| !is_answer_text(row))
        .map_or(0, |index| index + 1)
}

/// What a parked position asks of the next activation. `tail_while_busy`
/// rejoins the tail only while the session is still working; a session that
/// settled in the meantime restores the parked spot instead.
pub(super) fn transcript_position_landing(
    position: TranscriptScrollPosition,
    session_busy: bool,
) -> TranscriptLanding {
    if position.tail_while_busy && session_busy {
        TranscriptLanding::Tail
    } else if let Some(entry_id) = position.entry_id {
        TranscriptLanding::EntryPosition {
            entry_id,
            offset: position.offset.offset_in_item,
        }
    } else {
        TranscriptLanding::Position(position.offset)
    }
}

fn transcript_row_entry(session: &AgentSession, row: TranscriptRowKind) -> Option<Uuid> {
    match row {
        TranscriptRowKind::Message(index) | TranscriptRowKind::ResponseFooter(_, index) => {
            session.messages.get(index).map(|message| message.id)
        }
        TranscriptRowKind::TurnBlock(index) => session
            .transcript_blocks
            .get(index)?
            .activities
            .first()
            .map(|activity| activity.id),
        TranscriptRowKind::BossTrigger(id)
        | TranscriptRowKind::BossChatContext(id)
        | TranscriptRowKind::BossChatDeliverable(id)
        | TranscriptRowKind::PendingPrompt(id) => Some(id),
        _ => {
            let turn_id = row_turn_id(session, row)?;
            session
                .messages
                .iter()
                .find(|m| m.turn_id == Some(turn_id))
                .map(|m| m.id)
        }
    }
}

pub(super) fn row_turn_id(session: &AgentSession, row: TranscriptRowKind) -> Option<Uuid> {
    match row {
        TranscriptRowKind::Message(index) => session.messages.get(index)?.turn_id,
        TranscriptRowKind::TurnBlock(index) => session.transcript_blocks.get(index)?.turn_id,
        TranscriptRowKind::TurnFold(turn_id, _) => Some(turn_id),
        TranscriptRowKind::ResponseFooter(turn_id, _) => Some(turn_id),
        TranscriptRowKind::ChangedFiles(turn_id) => Some(turn_id),
        TranscriptRowKind::BossTrigger(message_id) => {
            session
                .messages
                .iter()
                .find(|message| message.id == message_id)?
                .turn_id
        }
        TranscriptRowKind::WorkingIndicator
        | TranscriptRowKind::BossChatDeliverable(_)
        | TranscriptRowKind::BossChatContext(_)
        | TranscriptRowKind::BossUnreadDivider(_)
        | TranscriptRowKind::HistoryBoundary
        | TranscriptRowKind::FutureBoundary
        | TranscriptRowKind::PendingPrompt(_)
        | TranscriptRowKind::QueuedEmployee
        | TranscriptRowKind::CounselRecommendation(_) => None,
    }
}

/// The response owning a row for cross-row hover affordances. A user's prompt
/// opens the turn but is not part of the response, so hovering it must not
/// reveal the assistant footer.
pub(super) fn response_row_turn_id(session: &AgentSession, row: TranscriptRowKind) -> Option<Uuid> {
    match row {
        TranscriptRowKind::Message(index) => {
            session
                .messages
                .get(index)
                .filter(|message| message.role == MessageRole::Assistant)?
                .turn_id
        }
        TranscriptRowKind::WorkingIndicator
        | TranscriptRowKind::BossChatDeliverable(_)
        | TranscriptRowKind::BossChatContext(_)
        | TranscriptRowKind::BossUnreadDivider(_)
        | TranscriptRowKind::HistoryBoundary
        | TranscriptRowKind::FutureBoundary
        | TranscriptRowKind::PendingPrompt(_)
        | TranscriptRowKind::QueuedEmployee
        | TranscriptRowKind::CounselRecommendation(_) => None,
        // The marker precedes the response it woke — like the prompt it
        // stands in for, it is not part of the response's hover group.
        TranscriptRowKind::BossTrigger(_) => None,
        TranscriptRowKind::TurnBlock(_)
        | TranscriptRowKind::TurnFold(..)
        | TranscriptRowKind::ResponseFooter(_, _)
        | TranscriptRowKind::ChangedFiles(_) => row_turn_id(session, row),
    }
}

pub(super) fn turn_fold_label(session: &AgentSession, turn_id: Uuid, failures: usize) -> String {
    let summary = turn_duration_label(session, turn_id);
    if failures == 0 {
        summary
    } else {
        format!("{summary} · {} {failures}", tr!("status_markers.failed"))
    }
}

fn turn_duration_label(session: &AgentSession, turn_id: Uuid) -> String {
    let Some(turn) = session.turns.iter().find(|turn| turn.id == turn_id) else {
        return tr!("transcript.worked");
    };
    let seconds = turn
        .completed_at
        .unwrap_or_else(unix_time)
        .saturating_sub(turn.provider_started_at.unwrap_or(turn.started_at))
        .max(1);
    let duration = format_worked_duration(seconds);
    if turn.status == TurnStatus::Interrupted {
        // "You stopped" is the user's own stop; a daemon or provider
        // interruption says so rather than blaming the person. Records
        // predating attribution keep the historical label.
        match turn.interruption {
            Some(waku_protocol::model::TurnInterruption::You) | None => {
                tr!("transcript.you_stopped_after", duration = duration)
            }
            Some(_) => tr!("transcript.interrupted_after", duration = duration),
        }
    } else {
        tr!("transcript.worked_for", duration = duration)
    }
}

pub(super) fn format_worked_duration(seconds: u64) -> String {
    fn unit(value: u64, singular_key: &str, plural_key: &str) -> String {
        if value == 1 {
            tr!(singular_key, count = value)
        } else {
            tr!(plural_key, count = value)
        }
    }

    match seconds {
        0..=59 => unit(seconds, "duration.second", "duration.seconds"),
        60..=3599 => {
            let minutes = seconds / 60;
            let seconds = seconds % 60;
            if seconds == 0 {
                unit(minutes, "duration.minute", "duration.minutes")
            } else {
                tr!(
                    "duration.two_units",
                    first = unit(minutes, "duration.minute", "duration.minutes"),
                    second = unit(seconds, "duration.second", "duration.seconds")
                )
            }
        }
        _ => {
            let hours = seconds / 3600;
            let minutes = (seconds % 3600) / 60;
            if minutes == 0 {
                unit(hours, "duration.hour", "duration.hours")
            } else {
                tr!(
                    "duration.two_units",
                    first = unit(hours, "duration.hour", "duration.hours"),
                    second = unit(minutes, "duration.minute", "duration.minutes")
                )
            }
        }
    }
}

/// The live indicator's elapsed label: "9s", "1m 5s", "1h 2m". Compact where
/// [`format_worked_duration`] is prose — the settled fold reads as a sentence,
/// while this one ticks every second beside the pulsing dots.
pub(super) fn format_working_elapsed(seconds: u64) -> String {
    match seconds {
        0..=59 => tr!("duration.seconds_short", count = seconds),
        60..=3599 => {
            let minutes = seconds / 60;
            match seconds % 60 {
                0 => tr!("duration.minutes_short", count = minutes),
                seconds => tr!(
                    "duration.two_units",
                    first = tr!("duration.minutes_short", count = minutes),
                    second = tr!("duration.seconds_short", count = seconds)
                ),
            }
        }
        _ => {
            let hours = seconds / 3600;
            match (seconds % 3600) / 60 {
                0 => tr!("duration.hours_short", count = hours),
                minutes => tr!(
                    "duration.two_units",
                    first = tr!("duration.hours_short", count = hours),
                    second = tr!("duration.minutes_short", count = minutes)
                ),
            }
        }
    }
}

/// Whether this user message is the prompt that opened its turn.
///
/// A steer accepted mid-turn joins the running turn as another user message,
/// so a turn can hold several. Only the opening prompt is a rewind boundary —
/// checkpoints and provider rollback are per turn, not per message. Messages
/// of a turn are contiguous, so this walks back only while the turn id holds
/// rather than scanning the session, which a per-frame row builder must avoid.
pub(super) fn message_opens_turn(messages: &[Message], message_index: usize) -> bool {
    let Some(turn_id) = messages
        .get(message_index)
        .filter(|message| message.role == MessageRole::User)
        .and_then(|message| message.turn_id)
    else {
        return false;
    };
    !messages[..message_index]
        .iter()
        .rev()
        .take_while(|earlier| earlier.turn_id == Some(turn_id))
        .any(|earlier| earlier.role == MessageRole::User)
}

pub(super) fn message_starts_followup_turn(messages: &[Message], message_index: usize) -> bool {
    messages
        .get(message_index)
        .is_some_and(|message| message.role == MessageRole::User)
        && messages[..message_index]
            .iter()
            .any(|message| message.role == MessageRole::User)
}

/// Whether this row's prompt earns the follow-up gap. The gap marks a turn
/// boundary, so a prompt that lands directly behind another prompt earns
/// nothing — two consecutive prompts cluster, with no row between them for
/// the gap to separate.
pub(super) fn row_starts_followup_turn(
    session: &AgentSession,
    rows: &[TranscriptRowKind],
    row_index: usize,
) -> bool {
    let Some(TranscriptRowKind::Message(message_index)) = rows.get(row_index).copied() else {
        return false;
    };
    message_starts_followup_turn(&session.messages, message_index)
        && !row_index
            .checked_sub(1)
            .and_then(|previous| rows.get(previous))
            .is_some_and(|previous| {
                matches!(
                    previous,
                    TranscriptRowKind::Message(previous_index)
                        if session
                            .messages
                            .get(*previous_index)
                            .is_some_and(|message| message.role == MessageRole::User)
                )
            })
}

/// The reports a [`TranscriptRowKind::BossTrigger`] row stands for, in
/// delivery order. Every opening report of a turn collapses behind the
/// first one's row; an accepted steer run gathers while no boss output —
/// a visible message or a turn block — separates it. Retries that redeliver
/// the same event fold onto its first landing.
pub(super) fn boss_trigger_group(session: &AgentSession, anchor: Uuid) -> Vec<&Message> {
    let Some(anchor_index) = session
        .messages
        .iter()
        .position(|message| message.id == anchor)
    else {
        return Vec::new();
    };
    let Some(trigger) = session.messages[anchor_index].report_trigger.as_ref() else {
        return Vec::new();
    };
    let members: Vec<usize> = match trigger.boundary {
        crate::model::ReportTriggerBoundary::Opening => {
            match session.messages[anchor_index].turn_id {
                Some(turn_id) => {
                    let has_opening_finish = session.messages.iter().any(|message| {
                        message.turn_id == Some(turn_id) && is_opening_finish(message)
                    });
                    session
                        .messages
                        .iter()
                        .enumerate()
                        .filter(|(_, message)| {
                            message.turn_id == Some(turn_id)
                                && message.report_trigger.as_ref().is_some_and(|trigger| {
                                    trigger.boundary == crate::model::ReportTriggerBoundary::Opening
                                        || (has_opening_finish
                                            && trigger.kind
                                                == crate::model::ReportTriggerKind::Finished
                                            && trigger.boundary
                                                == crate::model::ReportTriggerBoundary::Steer)
                                })
                        })
                        .map(|(index, _)| index)
                        .collect()
                }
                None => vec![anchor_index],
            }
        }
        crate::model::ReportTriggerBoundary::Steer => {
            let opening_finish_turns = session
                .messages
                .iter()
                .filter(|message| is_opening_finish(message))
                .filter_map(|message| message.turn_id)
                .collect::<HashSet<_>>();
            let is_run_member = |message: &Message| {
                message.hidden
                    && message.report_trigger.as_ref().is_some_and(|trigger| {
                        trigger.boundary == crate::model::ReportTriggerBoundary::Steer
                    })
                    && !is_steer_finish_in_opening_burst(message, &opening_finish_turns)
            };
            let mut members = vec![anchor_index];
            let mut index = anchor_index;
            while index > 0 {
                index -= 1;
                let message = &session.messages[index];
                if is_run_member(message) {
                    if steer_run_separated(session, index, *members.first().unwrap()) {
                        break;
                    }
                    members.insert(0, index);
                } else if !message.hidden || message.report_trigger.is_some() {
                    break;
                }
            }
            let mut index = anchor_index;
            while index + 1 < session.messages.len() {
                index += 1;
                let message = &session.messages[index];
                if is_run_member(message) {
                    if steer_run_separated(session, *members.last().unwrap(), index) {
                        break;
                    }
                    members.push(index);
                } else if !message.hidden || message.report_trigger.is_some() {
                    break;
                }
            }
            members
        }
    };
    let mut seen = HashSet::new();
    members
        .into_iter()
        .filter(|index| {
            session.messages[*index]
                .report_trigger
                .as_ref()
                .is_some_and(|trigger| trigger.kind != crate::model::ReportTriggerKind::PlanFinalized
                    && seen.insert(trigger.event_id))
        })
        .map(|index| &session.messages[index])
        .collect()
}

fn is_opening_finish(message: &Message) -> bool {
    message.report_trigger.as_ref().is_some_and(|trigger| {
        trigger.kind == crate::model::ReportTriggerKind::Finished
            && trigger.boundary == crate::model::ReportTriggerBoundary::Opening
    })
}

fn is_steer_finish_in_opening_burst(
    message: &Message,
    opening_finish_turns: &HashSet<Uuid>,
) -> bool {
    message
        .turn_id
        .is_some_and(|turn_id| opening_finish_turns.contains(&turn_id))
        && message.report_trigger.as_ref().is_some_and(|trigger| {
            trigger.kind == crate::model::ReportTriggerKind::Finished
                && trigger.boundary == crate::model::ReportTriggerBoundary::Steer
        })
}

/// Whether boss output — a message or a transcript block that renders —
/// separates the messages at `lo` and `hi`. Hidden prompts are invisible,
/// so an accepted run closes over them; another marker still separates.
fn steer_run_separated(session: &AgentSession, lo: usize, hi: usize) -> bool {
    session.messages[lo + 1..hi].iter().any(|message| {
        !message.hidden
            || message.report_trigger.as_ref().is_some_and(|trigger| {
                trigger.boundary == crate::model::ReportTriggerBoundary::Opening
            })
    }) || session
        .transcript_blocks
        .iter()
        .any(|block| block.after_message > lo && block.after_message <= hi)
}

/// The marker's layout family: an opening report takes the turn-boundary
/// gap and tight bottom padding; an accepted steer keeps ordinary spacing.
pub(super) fn boss_trigger_boundary(
    session: &AgentSession,
    anchor: Uuid,
) -> Option<crate::model::ReportTriggerBoundary> {
    session
        .messages
        .iter()
        .find(|message| message.id == anchor)?
        .report_trigger
        .as_ref()
        .map(|trigger| trigger.boundary)
}

/// Whether the row at `index` is an opening marker earning the turn gap —
/// the boundary space the hidden prompt it stands in for would have taken.
pub(super) fn boss_trigger_starts_followup_turn(
    session: &AgentSession,
    kind: TranscriptRowKind,
) -> bool {
    let TranscriptRowKind::BossTrigger(anchor) = kind else {
        return false;
    };
    let boundary = boss_trigger_boundary(session, anchor);
    let message_index = session
        .messages
        .iter()
        .position(|message| message.id == anchor);
    matches!(boundary, Some(crate::model::ReportTriggerBoundary::Opening))
        && message_index.is_some_and(|index| message_starts_followup_turn(&session.messages, index))
}

/// The marker row's minimum height and a burst entry's inset — the entry
/// glyph lands under the header's text (padding + chevron + gap + status
/// glyph + gap).
pub(super) const BOSS_TRIGGER_ROW_HEIGHT: f32 = 28.0;
pub(super) const BOSS_TRIGGER_ENTRY_INDENT: f32 = 11.5 + 8.0 + 12.0 + 8.0;

/// A report entry's leading glyph: the outcome's icon and tone. Color lives
/// only on this glyph — the words carry the meaning.
pub(super) fn boss_trigger_status(
    kind: crate::model::ReportTriggerKind,
    theme: &Theme,
) -> (&'static str, Hsla) {
    use crate::model::ReportTriggerKind;
    match kind {
        ReportTriggerKind::Finished => ("icons/circle-check.svg", theme.text_tertiary),
        ReportTriggerKind::Failed => ("icons/octagon-x.svg", theme.danger),
        ReportTriggerKind::Blocker
        | ReportTriggerKind::FinishedWithBlocker
        | ReportTriggerKind::Interrupted => ("icons/circle-alert.svg", theme.warning),
        ReportTriggerKind::PlanFinalized => ("icons/file-text.svg", theme.text_tertiary),
    }
}

/// The burst header's glyph: the worst outcome in the group — danger when
/// any report failed, warning when any flagged a blocker, tertiary
/// otherwise.
pub(super) fn boss_trigger_group_status(
    group: &[crate::model::ReportTrigger],
    theme: &Theme,
) -> (&'static str, Hsla) {
    use crate::model::ReportTriggerKind;
    if group
        .iter()
        .any(|trigger| trigger.kind == ReportTriggerKind::Failed)
    {
        return ("icons/octagon-x.svg", theme.danger);
    }
    if group.iter().any(|trigger| {
        matches!(
            trigger.kind,
            ReportTriggerKind::Blocker
                | ReportTriggerKind::FinishedWithBlocker
                | ReportTriggerKind::Interrupted
        )
    }) {
        return ("icons/circle-alert.svg", theme.warning);
    }
    ("icons/circle-check.svg", theme.text_tertiary)
}

/// The event-time label for one report: `{name} {outcome phrase}`, plus
/// "during this turn" when the provider accepted it into a turn already
/// open. `name` falls back to a generic employee — never a UUID.
pub(super) fn boss_trigger_entry_label(
    trigger: &crate::model::ReportTrigger,
    during_turn: bool,
) -> String {
    use crate::model::ReportTriggerKind;
    let name = if trigger.employee_name.is_empty() {
        match trigger.kind {
            ReportTriggerKind::PlanFinalized => tr!("boss.trigger_plan"),
            _ => tr!("boss.trigger_employee"),
        }
    } else {
        trigger.employee_name.clone()
    };
    let label = match trigger.kind {
        ReportTriggerKind::Finished => tr!("boss.trigger_finished", name = name),
        ReportTriggerKind::Failed => tr!("boss.trigger_failed", name = name),
        ReportTriggerKind::Blocker => tr!("boss.trigger_blocker", name = name),
        ReportTriggerKind::FinishedWithBlocker => {
            tr!("boss.trigger_finished_blocker", name = name)
        }
        ReportTriggerKind::Interrupted => {
            tr!("boss.trigger_interrupted", name = name)
        }
        ReportTriggerKind::PlanFinalized => {
            tr!("boss.trigger_plan_finalized", name = name)
        }
    };
    if during_turn {
        tr!("boss.trigger_during_turn", label = label)
    } else {
        label
    }
}

/// The full label including the job title — what the tooltip repeats when
/// the row truncates.
pub(super) fn boss_trigger_entry_tooltip(
    trigger: &crate::model::ReportTrigger,
    during_turn: bool,
) -> String {
    let label = boss_trigger_entry_label(trigger, during_turn);
    if trigger.job_title.is_empty() {
        label
    } else {
        format!("{label} · {}", trigger.job_title)
    }
}

/// The collapsed burst header: one uniform outcome from distinct employees
/// names them, anything else counts updates and calls out failures and
/// blockers.
pub(super) fn boss_trigger_burst_label(group: &[crate::model::ReportTrigger]) -> String {
    use crate::model::ReportTriggerKind;
    let count = group.len();
    let distinct = group
        .iter()
        .map(|trigger| trigger.employee)
        .collect::<HashSet<_>>()
        .len()
        == count;
    let all = |kind: ReportTriggerKind| group.iter().all(|trigger| trigger.kind == kind);
    if distinct && all(ReportTriggerKind::Finished) {
        return tr!("boss.trigger_employees_finished", count = count);
    }
    if distinct && all(ReportTriggerKind::Failed) {
        return tr!("boss.trigger_employees_failed", count = count);
    }
    if distinct && all(ReportTriggerKind::PlanFinalized) {
        return tr!("boss.trigger_plans_finalized", count = count);
    }
    let mut label = tr!("boss.trigger_updates", count = count);
    let failed = group
        .iter()
        .filter(|trigger| trigger.kind == ReportTriggerKind::Failed)
        .count();
    let blockers = group
        .iter()
        .filter(|trigger| {
            matches!(
                trigger.kind,
                ReportTriggerKind::Blocker | ReportTriggerKind::FinishedWithBlocker
            )
        })
        .count();
    if failed > 0 {
        label = format!(
            "{label} · {}",
            tr!("boss.trigger_updates_failed", count = failed)
        );
    }
    if blockers > 0 {
        let suffix = if blockers == 1 {
            tr!("boss.trigger_updates_blocker_one", count = blockers)
        } else {
            tr!("boss.trigger_updates_blocker_many", count = blockers)
        };
        label = format!("{label} · {suffix}");
    }
    label
}

#[cfg(test)]
mod counsel_row_splice_tests {
    use super::*;
    use waku_protocol::counsel::{CounselRecommendation, CounselStatus};

    fn record(id: u128, anchor: Option<Uuid>, status: CounselStatus) -> CounselRecommendation {
        CounselRecommendation {
            id: Uuid::from_u128(id),
            revision: 1,
            title: "t".into(),
            reason: "r".into(),
            instruction: "i".into(),
            sources: Vec::new(),
            status,
            created_at: 0,
            updated_at: 0,
            boss_session_id: None,
            completion_evidence: None,
            anchor,
            delivery_error: None,
            approved_revision: None,
        }
    }

    #[test]
    fn counsel_card_with_hidden_anchor_stays_in_its_originating_turn() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_hidden_turn("Review recent work");
        let anchor = session.messages.last().unwrap().id;
        session.push_message(MessageRole::Assistant, "Check the build.");
        session.finish_active_turn(TurnStatus::Completed);
        session.begin_turn("Next question");

        let card = record(1, Some(anchor), CounselStatus::Later);
        let mut rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
        splice_counsel_rows(&mut rows, &session, std::slice::from_ref(&card), false);
        let card_position = rows.iter().position(|row| {
            *row == TranscriptRowKind::CounselRecommendation(card.id)
        }).unwrap();
        let followup_position = rows.iter().position(|row| {
            *row == TranscriptRowKind::Message(2)
        }).unwrap();
        assert!(card_position < followup_position);
    }

    #[test]
    fn counsel_cards_seat_after_their_anchor_and_keep_order() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.push_message(MessageRole::User, "what next");
        let answer = session.messages.last().unwrap().id;
        session.push_message(MessageRole::Assistant, "check the audit");
        let anchor_message = session.messages.last().unwrap().id;
        let mut rows = vec![
            TranscriptRowKind::Message(0),
            TranscriptRowKind::Message(1),
        ];
        let recommendations = vec![
            record(1, Some(anchor_message), CounselStatus::Proposed),
            record(2, Some(anchor_message), CounselStatus::Dismissed),
            record(3, Some(answer), CounselStatus::Sent),
            // A record whose anchor fell out of the window tails the list.
            record(4, Some(Uuid::new_v4()), CounselStatus::Completed),
            record(5, None, CounselStatus::Proposed),
        ];
        let mut partial = rows.clone();
        splice_counsel_rows(&mut partial, &session, &recommendations, true);
        assert!(!partial.contains(&TranscriptRowKind::CounselRecommendation(Uuid::from_u128(4))));
        splice_counsel_rows(&mut rows, &session, &recommendations, false);
        assert_eq!(
            rows,
            vec![
                TranscriptRowKind::Message(0),
                TranscriptRowKind::CounselRecommendation(Uuid::from_u128(3)),
                TranscriptRowKind::Message(1),
                TranscriptRowKind::CounselRecommendation(Uuid::from_u128(1)),
                TranscriptRowKind::CounselRecommendation(Uuid::from_u128(2)),
                TranscriptRowKind::CounselRecommendation(Uuid::from_u128(4)),
                TranscriptRowKind::CounselRecommendation(Uuid::from_u128(5)),
            ]
        );
    }
}
