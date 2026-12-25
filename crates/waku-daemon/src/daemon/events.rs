use super::*;

/// Pump provider events for one runtime into the client's event stream.
///
/// Besides serialization this maintains the agent-surface bookkeeping: turn
/// state decides where queue-mode prompts wait, a finished turn drains that
/// queue in submission order, a `steerAccepted` echo is annotated with the
/// sending task, and a dead runtime drops its credential and registry entry
/// with it.
/// Every task must remain readable without a connected UI. Streaming deltas
/// update the resident projection; durable writes occur at semantic boundaries.
pub(super) fn record_boss_event(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    event: &DriverEvent,
) -> anyhow::Result<()> {
    record_event_with_prompt(task_state, task_store, session_id, event, &[], None)
}

/// Persist composer presentation with the submission, before publishing it.
pub(super) fn record_event_with_prompt(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    event: &DriverEvent,
    attachments: &[crate::model::MessageAttachment],
    presentation: Option<&waku_protocol::PromptPresentation>,
) -> anyhow::Result<()> {
    record_event_locked(
        &mut task_state.lock(),
        task_store,
        session_id,
        event,
        attachments,
        presentation,
    )
}

fn record_event_locked(
    state: &mut PersistedState,
    task_store: &StateStore,
    session_id: Uuid,
    event: &DriverEvent,
    attachments: &[crate::model::MessageAttachment],
    presentation: Option<&waku_protocol::PromptPresentation>,
) -> anyhow::Result<()> {
    use crate::model::{ActivityItem, MessageRole, ReasoningBlock, TranscriptBlock};
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|entry| entry.id == session_id)
    else {
        return Ok(());
    };
    task_store.hydrate(session)?;
    let durable_submission = if let DriverEvent::PromptSubmitted { message_id, .. } = event
        && presentation.is_some_and(|presentation| presentation.from_durable_queue)
    {
        anyhow::ensure!(
            session
                .queued_messages
                .iter()
                .any(|queued| queued.id == *message_id && queued.durable),
            "the saved follow-up was already sent or removed"
        );
        if session.active_turn_id().is_some() {
            return Err(waku_protocol::RpcError::configuration_rejected(
                "the saved follow-up is no longer ready to send",
            )
            .into());
        }
        // Consumption and the transcript row commit together before an
        // attempted provider call. A failed write leaves the chip parked.
        Some(session.clone())
    } else {
        None
    };
    let user_stopped = session.turns.last().is_some_and(|turn| {
        turn.status == TurnStatus::Interrupted
            && turn.interruption == Some(crate::model::TurnInterruption::You)
    });
    // Output already in flight at Stop still belongs to the interrupted
    // turn. A new PromptSubmitted opens the next turn.
    if user_stopped
        && matches!(
            event,
            DriverEvent::TurnStarted
                | DriverEvent::TurnParked
                | DriverEvent::TextItem(_)
                | DriverEvent::TextDelta(_)
                | DriverEvent::ReasoningDelta(_)
                | DriverEvent::Activity { .. }
                | DriverEvent::RichActivity(_)
                | DriverEvent::Permission { .. }
                | DriverEvent::UserInputRequested { .. }
                | DriverEvent::TurnFinished { .. }
        )
    {
        return Ok(());
    }
    if matches!(
        event,
        DriverEvent::PromptSubmitted { .. } | DriverEvent::TurnStarted
    ) {
        anyhow::ensure!(
            session.archived_at.is_none(),
            "Boss chat is archived; reopen the active Boss chat"
        );
    }
    let now = std::time::Instant::now();
    let previous_hint = session.compaction_hint(now);
    session.observe_compaction(event, now);
    if session.compaction_hint(now) == Some(waku_protocol::compaction::CompactionHint::Likely)
        && previous_hint != Some(waku_protocol::compaction::CompactionHint::Likely)
    {
        eprintln!(
            "likely silent compaction in session {session_id}: delayed first activity and context usage drop (advisory only)"
        );
    }
    let mut activity = None;
    match event {
        DriverEvent::AgentPresetSelected(preset) => session.agent_preset.clone_from(preset),
        DriverEvent::AutoTitleUpdated(title) => {
            session.set_provider_title(title.clone());
        }
        DriverEvent::AvailableCommands(commands) => session.available_commands.clone_from(commands),
        DriverEvent::PromptSubmitted {
            message,
            turn_id,
            message_id,
            sent_by_task,
            hidden,
            report_trigger,
            reference_context,
        } => {
            session.adopt_submitted_prompt(
                message,
                *turn_id,
                *message_id,
                *sent_by_task,
                *hidden,
                report_trigger.clone(),
            );
            if let Some(prompt) = session
                .messages
                .iter_mut()
                .find(|message| message.id == *message_id)
            {
                prompt.reference_context = reference_context.clone();
                if let Some(presentation) = presentation {
                    prompt
                        .display_content
                        .clone_from(&presentation.display_content);
                    prompt.atoms.clone_from(&presentation.atoms);
                }
                if !attachments.is_empty() {
                    prompt.attachments = attachments.to_vec();
                    // The composer appends exact mention strings. Strip only
                    // that suffix; whitespace within a filename is literal.
                    let mut body = message.as_str();
                    for attachment in attachments.iter().rev() {
                        let mention = format!("@{}", attachment.mention);
                        let Some(prefix) = body.strip_suffix(&mention) else {
                            break;
                        };
                        if !prefix.is_empty()
                            && !prefix.chars().next_back().is_some_and(char::is_whitespace)
                        {
                            break;
                        }
                        body = prefix.trim_end();
                    }
                    if prompt.display_content.is_none() && body != message.as_str() {
                        prompt.display_content = Some(body.to_owned());
                    }
                }
            }
        }
        DriverEvent::TurnStarted => {
            if session.pending_provider_context.is_some()
                && super::prompt_delivery::has_provider_switch_handoff(session)
            {
                session.pending_provider_context = None;
            }
            if session.active_turn_id().is_none() {
                session.begin_provider_turn();
            }
            session.mark_active_turn_provider_started();
            session.status = SessionStatus::Working;
        }
        DriverEvent::TurnParked => session.status = SessionStatus::Background,
        DriverEvent::TurnCancelled => {
            if let Some(turn) = session
                .turns
                .last()
                .filter(|turn| turn.status == TurnStatus::Running)
                && !session.messages.iter().any(|message| {
                    message.turn_id == Some(turn.id) && message.role == MessageRole::Assistant
                })
            {
                let text = if turn.provider_turn_started {
                    crate::tr!("session.stopped")
                } else {
                    crate::tr!("session.stopped_before_start")
                };
                session.push_notice_message(
                    MessageRole::Assistant,
                    text,
                    crate::model::TranscriptNotice::Status {
                        kind: crate::model::TranscriptNoticeStatus::Stopped,
                    },
                );
            }
            for message in &mut session.messages {
                message.streaming = false;
            }
            for block in &mut session.transcript_blocks {
                for item in &mut block.activities {
                    item.complete = true;
                    if let Some(reasoning) = &mut item.reasoning {
                        reasoning.finished_at_ms = crate::model::unix_time() * 1000;
                    }
                }
            }
            session.interrupt_active_turn(crate::model::TurnInterruption::You);
            session.status = SessionStatus::Idle;
        }
        DriverEvent::TextItem(_) | DriverEvent::TextDelta(_) => {
            if let Some(item) = session
                .transcript_blocks
                .last_mut()
                .and_then(|block| block.activities.last_mut())
                && item.reasoning.is_some()
                && !item.complete
            {
                item.complete = true;
                if let Some(reasoning) = &mut item.reasoning {
                    reasoning.finished_at_ms = crate::model::unix_time_millis();
                }
            }
            waku_protocol::streaming::apply_assistant_text(session, event, true);
        }
        DriverEvent::ReasoningDelta(text) => {
            if text.is_empty() {
                return Ok(());
            }
            if let Some(message) = session.messages.last_mut() {
                message.streaming = false;
            }
            let turn = session.active_turn_id();
            let reasoning = session
                .transcript_blocks
                .last_mut()
                .filter(|block| {
                    block.turn_id == turn && block.after_message == session.messages.len()
                })
                .and_then(|block| block.activities.last_mut())
                .and_then(|item| item.reasoning.as_mut());
            if let Some(reasoning) = reasoning {
                reasoning.content.push_str(text);
                reasoning.finished_at_ms = crate::model::unix_time_millis();
            } else {
                activity = Some(ActivityItem::from_reasoning(
                    ReasoningBlock {
                        content: text.clone(),
                        started_at_ms: crate::model::unix_time() * 1000,
                        finished_at_ms: 0,
                    },
                    false,
                ));
            }
        }
        DriverEvent::Activity {
            id,
            kind,
            title,
            detail,
            complete,
        } => {
            activity = Some(ActivityItem::new(
                id.clone(),
                *kind,
                title,
                detail.clone(),
                *complete,
            ));
        }
        DriverEvent::RichActivity(item) => {
            activity = Some(item.clone());
        }
        DriverEvent::GoalUpdated(goal) => {
            if !session
                .thread_goal
                .as_ref()
                .is_some_and(|goal| goal.managed_id.is_some())
            {
                session.thread_goal = goal.clone();
            }
        }
        DriverEvent::UsageUpdated {
            context_tokens,
            context_window,
        } => {
            let usage = session.context_usage.get_or_insert(Default::default());
            if let Some(tokens) = context_tokens {
                usage.tokens = *tokens;
            }
            if let Some(window) = context_window {
                usage.window = Some(*window);
            }
        }
        DriverEvent::Permission { .. } | DriverEvent::UserInputRequested { .. } => {
            session.status = SessionStatus::Waiting
        }
        DriverEvent::TurnFinished {
            success, summary, ..
        } => {
            for message in &mut session.messages {
                message.streaming = false;
            }
            session.last_reply_at = Some(crate::model::unix_time());
            session.finish_active_turn(if *success {
                TurnStatus::Completed
            } else {
                TurnStatus::Failed
            });
            session.status = if *success {
                SessionStatus::Idle
            } else {
                SessionStatus::Failed
            };
            if let Some(summary) = summary.as_ref().filter(|_| !*success) {
                session.push_message(MessageRole::System, summary);
            }
            for block in &mut session.transcript_blocks {
                for item in &mut block.activities {
                    item.complete = true;
                    if let Some(reasoning) = &mut item.reasoning {
                        reasoning.finished_at_ms = crate::model::unix_time() * 1000;
                    }
                }
            }
        }
        DriverEvent::Error(message) | DriverEvent::LocalizedError { message, .. } => {
            session.push_message(MessageRole::System, message);
            session.status = SessionStatus::Failed;
        }
        DriverEvent::ProcessExited => {
            if session.active_turn_id().is_some() {
                session.interrupt_active_turn(crate::model::TurnInterruption::Provider);
            }
            if session.status.is_busy() {
                session.status = SessionStatus::Failed;
            }
        }
        _ => return Ok(()),
    }
    if let Some(mut item) = activity {
        let turn = session.active_turn_id();
        let existing = item.source_id.as_ref().and_then(|id| {
            session
                .transcript_blocks
                .iter_mut()
                .filter(|block| block.turn_id == turn || item.mcp_status_server().is_some())
                .flat_map(|block| &mut block.activities)
                .find(|stored| stored.source_id.as_ref() == Some(id))
        });
        if let Some(existing) = existing {
            item.id = existing.id;
            *existing = item;
        } else {
            if item.mcp_status_server().is_none()
                && let Some(message) = session.messages.last_mut()
            {
                message.streaming = false;
            }
            if !session.transcript_blocks.last().is_some_and(|block| {
                block.turn_id == turn && block.after_message == session.messages.len()
            }) {
                session.transcript_blocks.push(TranscriptBlock {
                    after_message: session.messages.len(),
                    turn_id: turn,
                    activities: Vec::new(),
                });
            }
            session
                .transcript_blocks
                .last_mut()
                .unwrap()
                .activities
                .push(item);
        }
    }
    session.updated_at = crate::model::unix_time();
    state.mark_session_dirty(session_id);
    if !stream_projection_event(event)
        && let Err(error) = task_store.save(state)
    {
        if let Some(previous) = durable_submission
            && let Some(session) = state.session_mut(session_id)
        {
            *session = previous;
        }
        return Err(error.into());
    }
    Ok(())
}

fn stream_projection_event(event: &DriverEvent) -> bool {
    matches!(
        event,
        DriverEvent::TextItem(_)
            | DriverEvent::TextDelta(_)
            | DriverEvent::ReasoningDelta(_)
            | DriverEvent::UsageUpdated { .. }
            | DriverEvent::Activity {
                complete: false,
                ..
            }
    ) || matches!(event, DriverEvent::RichActivity(item) if !item.complete)
}

/// Settle a durable user steer into the active turn under the same message id
/// that identified its queued submission. A rotation that happens before the
/// provider acknowledgement therefore carries the queue row; one that happens
/// after acceptance carries the transcript message instead.
fn record_accepted_user_steer(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    submission_id: Uuid,
    message: &str,
) -> anyhow::Result<()> {
    use crate::model::MessageRole;
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return Ok(());
    };
    task_store.hydrate(session)?;
    let Some(turn_id) = session.active_turn_id() else {
        // A provider can acknowledge after its turn has already settled. Keep
        // the durable queue entry so the next Boss generation can deliver it.
        return Ok(());
    };
    if session.messages.iter().any(|stored| {
        stored.id == submission_id && stored.turn_id == Some(turn_id) && stored.content == message
    }) {
        session
            .queued_messages
            .retain(|queued| queued.id != submission_id);
        state.mark_session_dirty(session_id);
        task_store.save(&mut state)?;
        return Ok(());
    }
    let queued = session
        .queued_messages
        .iter()
        .find(|queued| queued.id == submission_id)
        .cloned();
    session
        .queued_messages
        .retain(|queued| queued.id != submission_id);

    if let Some(preview) = session
        .messages
        .iter_mut()
        .find(|stored| stored.id == submission_id)
    {
        preview.role = MessageRole::User;
        preview.content = message.to_owned();
        preview.turn_id = Some(turn_id);
        preview.streaming = false;
        if let Some(queued) = queued {
            preview.display_content = queued.display_content;
            preview.attachments = queued.attachments;
            preview.atoms = queued.atoms;
        }
    } else {
        let queued = queued.unwrap_or_else(|| crate::model::QueuedMessage::new(message));
        let appended = session.push_user_message_with_presentation(
            message,
            queued.display_content,
            queued.attachments,
            queued.atoms,
            None,
        );
        if let Some(stored) = session
            .messages
            .iter_mut()
            .find(|stored| stored.id == appended)
        {
            stored.id = submission_id;
            stored.turn_id = Some(turn_id);
        }
    }
    session.updated_at = crate::model::unix_time();
    session.last_reply_at = Some(session.updated_at);
    session.record_steer_accepted();
    state.mark_session_dirty(session_id);
    task_store.save(&mut state)?;
    Ok(())
}

#[cfg(test)]
mod recency_tests {
    use super::*;

    #[test]
    fn accepted_steer_refreshes_persisted_recency_with_or_without_a_preview() {
        for preview in [false, true] {
            let root = std::env::temp_dir().join(format!("steer-recency-{}", Uuid::new_v4()));
            let store = StateStore::daemon(root.join("app.db"));
            let mut state = PersistedState::fresh(root.join("repo"));
            let session = &mut state.sessions[0];
            let turn_id = session.begin_turn("first");
            session.last_reply_at = Some(1);
            let queued = crate::model::QueuedMessage::new("follow-up");
            let submission_id = queued.id;
            session.queued_messages.push(queued);
            if preview {
                let mut message =
                    crate::model::Message::new(crate::model::MessageRole::User, "follow-up");
                message.id = submission_id;
                session.messages.push(message);
            }
            let session_id = session.id;
            store.save(&mut state).unwrap();
            let state = Mutex::new(state);

            record_accepted_user_steer(&state, &store, session_id, submission_id, "follow-up")
                .unwrap();

            let restored = store.load_session_detail(session_id).unwrap().unwrap();
            assert!(restored.last_reply_at.unwrap() > 1);
            assert_eq!(restored.active_turn_id(), Some(turn_id));
            assert!(restored.queued_messages.is_empty());
            assert_eq!(restored.messages.len(), 2);
            assert_eq!(restored.messages[1].id, submission_id);
            assert_eq!(restored.messages[1].turn_id, Some(turn_id));
            drop(store);
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

/// The generation the rotation journal currently assigns a session, for
/// binding transport and continuity observations to durable ownership.
#[cfg(test)]
fn boss_journal_generation(boss: &crate::boss::BossService, session_id: Uuid) -> Option<u64> {
    let journal = crate::boss_rotation::RotationJournal::load(&boss.root().join("rotation.json"))
        .unwrap_or_default();
    if let Some(intent) = &journal.intent {
        if intent.new_session_id == session_id {
            return Some(intent.old_generation.saturating_add(1));
        }
        if intent.old_session_id == session_id {
            return Some(intent.old_generation);
        }
    }
    if boss.is_boss(session_id) {
        return Some(journal.generation);
    }
    journal.rotations.iter().rev().find_map(|rotation| {
        if rotation.new_session_id == session_id {
            Some(rotation.old_generation.saturating_add(1))
        } else if rotation.old_session_id == session_id {
            Some(rotation.old_generation)
        } else {
            None
        }
    })
}

/// Compaction requests an ordinary refresh without revoking coordination.
/// Reinstate canonical instructions on the next outbound prompt even if the
/// current provider turn has not settled enough to rotate yet. Generic events
/// cannot accept, reject or authorize replay of exact continuity packages.
pub(super) fn boss_continuity_note_event(
    boss: &crate::boss::BossService,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    event: &DriverEvent,
) {
    if !boss.is_boss(session_id) {
        return;
    }
    use waku_boss::rotation_continuity::ContinuityLedger;
    let path = boss.root().join("continuity.json");
    let now = crate::model::unix_time();
    match event {
        // Generic activity/turn/error signals carry no exact package receipt.
        // In particular process exit and failed turns leave acceptance unknown.
        DriverEvent::RichActivity(item) if crate::model::is_context_compaction(item) => {
            eprintln!(
                "Boss compaction on session {session_id}: {}; refresh requested without fencing coordination",
                item.title,
            );
            boss.reset_context(session_id);
            boss.router_defer_context(session_id);
            let recorded = ContinuityLedger::update(&path, |ledger| {
                if !ledger.has_incident(session_id) {
                    ledger.record_compaction_incident(
                        session_id,
                        now,
                        format!("provider compaction activity: {}", item.title),
                    );
                    true
                } else {
                    false
                }
            });
            match recorded {
                Ok(true) => {
                    let notice = (|| -> anyhow::Result<()> {
                        let mut state = task_state.lock();
                        if let Some(session) = state.session_mut(session_id) {
                            task_store.hydrate(session)?;
                            session.push_message(
                                crate::model::MessageRole::System,
                                "Boss context was compacted. Your instructions and active work are saved; a fresh session is pending.",
                            );
                            task_store.save(&mut state)?;
                        }
                        Ok(())
                    })();
                    if let Err(error) = notice {
                        eprintln!("could not save the Boss compaction notice: {error:#}");
                    }
                }
                Ok(false) => {}
                Err(error) => eprintln!("could not record the Boss compaction incident: {error:#}"),
            }
        }
        _ => {}
    }
}

/// Test-only conversion of the real provider event stream. The future guard
/// can enrich these observations with its measured bound and logical
/// delivery id without moving the provider-side observation point.
#[cfg(test)]
fn boss_rotation_driver_observation(
    session_id: Uuid,
    runtime_id: Uuid,
    owner_generation: Option<u64>,
    event: &DriverEvent,
) -> Option<waku_boss::rotation_oracle::RotationObservation> {
    use waku_boss::rotation_oracle::{
        AdmissionBoundary, CompactionStage, ContextSample, ContextSampleSource, ProviderCompaction,
        ProviderTransport, ProviderTransportStatus, RotationObservation,
    };
    match event {
        DriverEvent::TurnStarted => {
            Some(RotationObservation::ProviderTransport(ProviderTransport {
                delivery_id: format!("provider-turn:{session_id}:{runtime_id}"),
                session_id,
                runtime_id,
                owner_generation,
                boundary: AdmissionBoundary::Request,
                status: ProviderTransportStatus::Accepted,
            }))
        }
        DriverEvent::SteerAccepted { .. } => {
            Some(RotationObservation::ProviderTransport(ProviderTransport {
                delivery_id: format!("provider-steer:{session_id}:{runtime_id}"),
                session_id,
                runtime_id,
                owner_generation,
                boundary: AdmissionBoundary::Continuation,
                status: ProviderTransportStatus::Accepted,
            }))
        }
        DriverEvent::SteerRejected { .. } => {
            Some(RotationObservation::ProviderTransport(ProviderTransport {
                delivery_id: format!("provider-steer:{session_id}:{runtime_id}"),
                session_id,
                runtime_id,
                owner_generation,
                boundary: AdmissionBoundary::Continuation,
                status: ProviderTransportStatus::Rejected,
            }))
        }
        DriverEvent::UsageUpdated {
            context_tokens,
            context_window,
        } => Some(RotationObservation::ContextSample(ContextSample {
            session_id,
            runtime_id,
            owner_generation,
            context_tokens: context_tokens.unwrap_or_default(),
            context_window: *context_window,
            source: ContextSampleSource::ProviderReport,
        })),
        DriverEvent::RichActivity(item) if crate::model::is_context_compaction(item) => Some(
            RotationObservation::ProviderCompaction(ProviderCompaction {
                session_id,
                runtime_id,
                owner_generation,
                stage: if item.failed {
                    CompactionStage::Failed
                } else if item.complete {
                    CompactionStage::Completed
                } else {
                    CompactionStage::Started
                },
            }),
        ),
        _ => None,
    }
}

/// Record a turn's end the daemon ordered itself — a supervisor stop, a
/// queued-ticket cancel, or a mid-flight reconfigure. The turn closes
/// `Interrupted` attributed to the daemon, the session reads idle rather
/// than failed, open activities complete, and `notice` — when given —
/// lands as the transcript's interruption row. Unlike a provider-reported
/// `TurnFinished { success: false }` nothing here reads as a failure.
pub(super) fn record_daemon_interrupt(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    notice: Option<&str>,
) -> anyhow::Result<()> {
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|entry| entry.id == session_id)
    else {
        return Ok(());
    };
    task_store.hydrate(session)?;
    if session.active_turn_id().is_some() {
        session.interrupt_active_turn(crate::model::TurnInterruption::Daemon);
    }
    session.status = SessionStatus::Idle;
    if let Some(notice) = notice {
        session.push_notice_message(
            crate::model::MessageRole::Assistant,
            notice,
            crate::model::TranscriptNotice::Status {
                kind: crate::model::TranscriptNoticeStatus::Interrupted,
            },
        );
    }
    for block in &mut session.transcript_blocks {
        for item in &mut block.activities {
            item.complete = true;
            if let Some(reasoning) = &mut item.reasoning {
                reasoning.finished_at_ms = crate::model::unix_time() * 1000;
            }
        }
    }
    session.updated_at = crate::model::unix_time();
    state.mark_session_dirty(session_id);
    task_store.save(&mut state)?;
    Ok(())
}

fn normalize_reasoning(event: &mut DriverEvent, pending_newlines: &mut usize) {
    match event {
        DriverEvent::ReasoningDelta(delta) => {
            let mut text = String::new();
            waku_protocol::streaming::push_reasoning_delta(&mut text, pending_newlines, delta);
            *delta = text;
        }
        DriverEvent::TextItem(_)
        | DriverEvent::TextDelta(_)
        | DriverEvent::TurnStarted
        | DriverEvent::TurnFinished { .. }
        | DriverEvent::Activity { .. }
        | DriverEvent::RichActivity(_) => *pending_newlines = 0,
        _ => {}
    }
}

fn transcript_only(event: &DriverEvent) -> bool {
    matches!(
        event,
        DriverEvent::TextItem(_) | DriverEvent::TextDelta(_) | DriverEvent::ReasoningDelta(_)
    )
}

/// A later unrelated save must never flush part of a failed page. Back up
/// only what assistant text and reasoning can change, even on long tasks.
fn stream_rollback(
    session: &crate::model::AgentSession,
    batch: &[DriverEvent],
) -> impl FnOnce(&mut crate::model::AgentSession) + use<> {
    let updated_at = session.updated_at;
    let monitor = session.compaction_monitor.clone();
    let message_count = session.messages.len();
    let block_count = session.transcript_blocks.len();
    let activity_count = session
        .transcript_blocks
        .last()
        .map_or(0, |block| block.activities.len());
    let reasoning = session
        .transcript_blocks
        .last()
        .and_then(|block| block.activities.last())
        .and_then(|item| {
            let reasoning = item.reasoning.as_ref()?;
            Some((
                item.complete,
                reasoning.content.len(),
                reasoning.finished_at_ms,
            ))
        });
    // TextItem can replace a previous item in the current turn. Plain
    // deltas and reasoning can only touch the final message.
    let mut items = HashMap::new();
    for event in batch {
        if let DriverEvent::TextItem(item) = event {
            let replaces = items.entry(item.id.as_str()).or_insert(false);
            *replaces |= item.complete && !item.text.is_empty();
        }
    }
    let turn = session.active_turn_id();
    let messages: Vec<_> = session
        .messages
        .iter()
        .enumerate()
        .rev()
        .take_while(|(i, m)| {
            *i + 1 == message_count
                || (!items.is_empty() && (m.turn_id.is_none() || m.turn_id == turn))
        })
        .filter_map(|(i, m)| {
            let changes = m.provider_item_id.as_deref().and_then(|id| items.get(id));
            if i + 1 != message_count && changes.is_none() {
                return None;
            }
            // Ordinary deltas are append-only. Copy old bytes only if an
            // item completion can replace them.
            let original = (changes == Some(&true)).then(|| m.content.clone());
            Some((i, m.content.len(), original, m.streaming))
        })
        .collect();
    move |session| {
        session.updated_at = updated_at;
        session.compaction_monitor = monitor;
        session.messages.truncate(message_count);
        for (i, len, original, streaming) in messages {
            let message = &mut session.messages[i];
            if let Some(original) = original {
                message.content = original;
            } else {
                message.content.truncate(len);
            }
            message.streaming = streaming;
        }
        session.transcript_blocks.truncate(block_count);
        if let Some(block) = session.transcript_blocks.last_mut() {
            block.activities.truncate(activity_count);
            if let Some((complete, len, finished_at)) = reasoning
                && let Some(item) = block.activities.last_mut()
                && let Some(reasoning) = &mut item.reasoning
            {
                item.complete = complete;
                reasoning.content.truncate(len);
                reasoning.finished_at_ms = finished_at;
            }
        }
    }
}

fn checkpoint_stream(
    state: &mut PersistedState,
    store: &StateStore,
    owner: &crate::persistence::StableLinkRow,
    sequence: u64,
    batch: &[DriverEvent],
) -> anyhow::Result<()> {
    anyhow::ensure!(
        batch.iter().all(transcript_only),
        "unexpected non-transcript event"
    );
    let id = owner.session_id;
    let was_dirty = state.is_session_dirty(id);
    let session = state
        .sessions
        .iter_mut()
        .find(|session| session.id == id)
        .ok_or_else(|| anyhow::anyhow!("stable-runtime session is missing"))?;
    store.hydrate(session)?;
    let restore = stream_rollback(session, batch);
    let result = batch
        .iter()
        .try_for_each(|event| record_event_locked(state, store, id, event, &[], None))
        .and_then(|()| Ok(store.save_stable_stream(state, owner, sequence)?));
    if result.is_err() {
        restore(
            state
                .session_mut(id)
                .expect("stream projection retains its session"),
        );
        if !was_dirty {
            state.unmark_sessions_dirty(&std::collections::HashSet::from([id]));
        }
    }
    result
}

#[test]
fn stable_stream_rollback_survives_a_later_ordinary_save() {
    use crate::model::TextItem;
    let root = std::env::temp_dir().join(format!("stream-rollback-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let id = state.sessions[0].id;
    state.sessions[0].begin_turn("first");
    store.save(&mut state).unwrap();
    let mut row =
        crate::persistence::StableLinkRow::admit("goddard", id, Uuid::new_v4(), Uuid::new_v4());
    store.stable_link_save(&row).unwrap();
    let item = |text: &str, complete| {
        DriverEvent::TextItem(TextItem {
            id: "earlier".into(),
            text: text.into(),
            complete,
        })
    };
    checkpoint_stream(
        &mut state,
        &store,
        &row,
        3,
        &[
            item("original", false),
            DriverEvent::TextDelta("later".into()),
            DriverEvent::ReasoningDelta("thinking".into()),
        ],
    )
    .unwrap();
    row.applied_seq = 3;
    let original = serde_json::to_value(&state.sessions[0]).unwrap();
    let batch = [
        DriverEvent::ReasoningDelta(" more".into()),
        item("replacement", true),
        DriverEvent::TextDelta("another".into()),
        DriverEvent::ReasoningDelta("new".into()),
    ];
    // Force a CAS failure after the entire page has been projected.
    let mut stale = row.clone();
    stale.applied_seq = 2;
    assert!(checkpoint_stream(&mut state, &store, &stale, 7, &batch).is_err());
    assert_eq!(serde_json::to_value(&state.sessions[0]).unwrap(), original);
    assert!(!state.is_session_dirty(id));
    state.mark_session_dirty(id);
    store.save(&mut state).unwrap();
    let saved = store.load_session_detail(id).unwrap().unwrap();
    assert_eq!(saved.messages[1].content, "original");
    assert_eq!(saved.messages[2].content, "later");
    assert_eq!(
        saved.transcript_blocks[0].activities[0]
            .reasoning
            .as_ref()
            .unwrap()
            .content,
        "thinking"
    );
    assert_eq!(store.stable_link(id).unwrap().unwrap(), row);
    assert!(checkpoint_stream(&mut state, &store, &row, 4, &[DriverEvent::TurnCancelled]).is_err());
    std::fs::remove_dir_all(root).ok();
}

pub(super) fn forward_driver_events(
    session_id: Uuid,
    runtime_id: Uuid,
    event_receiver: crossbeam_channel::Receiver<DriverEvent>,
    events: EventSink,
    driver: DriverHandle,
    agent: Arc<crate::agent::AgentState>,
    task_state: Arc<Mutex<PersistedState>>,
    task_store: Arc<StateStore>,
    sessions: Arc<Mutex<HashMap<Uuid, RuntimeEntry>>>,
    lifecycles: Arc<RuntimeLifecycles>,
    automations: Arc<AutomationService>,
    boss: Arc<crate::boss::BossService>,
    auto_prompts: Arc<AutoPromptService>,
    repo_maps: Arc<(Mutex<RepoMaps>, Condvar)>,
    data_dir: std::path::PathBuf,
) {
    let lifecycle = lifecycles.session(session_id);
    let mut page_owner = None;
    let mut pending_reasoning_newlines = 0;
    let mut pending = std::collections::VecDeque::new();
    let mut checkpoint: Option<(
        crate::stable_runtime::StableLink,
        crate::persistence::StableLinkRow,
        crate::model::RuntimeEventCursor,
    )> = None;
    while let Some(event) = pending.pop_front().or_else(|| event_receiver.recv().ok()) {
        #[cfg(test)]
        if let Some(received) = lifecycles.event_received.lock().clone() {
            received(session_id, runtime_id);
        }
        // Registration and teardown use this same gate. Keep it through every
        // effect below so replacement cannot win a check/effect race.
        let owner = lifecycle.lock();
        let managed = boss.is_managed(session_id);
        let stale = (checkpoint.is_none()
            && lifecycles
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire))
            || !sessions
                .lock()
                .get(&session_id)
                .is_some_and(|entry| entry.runtime_id == runtime_id)
            || (managed
                && boss.employee_lifecycle(session_id)
                    == Some(waku_protocol::boss::EmployeeLifecycle::Queued));
        if stale {
            let exited = match &event {
                DriverEvent::ProcessExited => true,
                DriverEvent::RuntimeEventBatch { events, .. } => events
                    .iter()
                    .any(|event| matches!(event, DriverEvent::ProcessExited)),
                _ => false,
            };
            if exited {
                // A queued employee can still own the dying entry. Retire
                // that runtime, while preserving the queued session's state.
                let removed = {
                    let mut sessions = sessions.lock();
                    sessions
                        .get(&session_id)
                        .is_some_and(|entry| entry.runtime_id == runtime_id)
                        .then(|| sessions.remove(&session_id))
                        .flatten()
                };
                if removed.is_some() {
                    owner.set(None);
                }
                events
                    .for_session(session_id, runtime_id)
                    .end_session_runtime();
                drop_detached(removed);
                break;
            }
            if let Some((link, ..)) = checkpoint.take() {
                link.fail_checkpoint();
                break;
            }
            continue;
        }
        owner.set(Some(runtime_id));
        // The socket can signal this exact driver while its mailbox is busy.
        // Record that intent before the provider's resulting event, under the
        // same ownership gate as ordinary Stop. A retired driver's latch never
        // reaches this point, so it cannot stop a replacement's turn.
        if driver.take_user_cancel() {
            agent.note_user_stop(session_id);
            let cancelled = DriverEvent::TurnCancelled;
            if let Err(error) = record_boss_event(&task_state, &task_store, session_id, &cancelled)
            {
                eprintln!("could not record user Stop {session_id}: {error:#}");
            }
            match event_to_wire(cancelled) {
                Ok(event) => {
                    let _ = events.send(event);
                }
                Err(error) => eprintln!("could not publish user Stop {session_id}: {error:#}"),
            }
        }
        let stable = sessions
            .lock()
            .get(&session_id)
            .and_then(|entry| entry.stable.clone());
        if let DriverEvent::RuntimeEventBatch {
            cursor,
            events: mut batch,
        } = event
        {
            let Some(link) = stable else {
                break;
            };
            // These events have no lifecycle effects. Keep the entire page
            // private until its transcript and cursor commit together. A crash
            // therefore leaves either the old live cursor or the new one.
            if batch.iter().all(transcript_only) {
                for event in &mut batch {
                    normalize_reasoning(event, &mut pending_reasoning_newlines);
                }
                let committed = link.checkpoint_owner(&cursor).and_then(|row| {
                    checkpoint_stream(
                        &mut task_state.lock(),
                        &task_store,
                        &row,
                        cursor.sequence,
                        &batch,
                    )
                });
                if let Err(error) = committed {
                    report_stable_checkpoint_failure(&link, &events, session_id, runtime_id, error);
                    break;
                }
                link.acknowledge_checkpoint(&cursor);
                if let Some(entry) = sessions.lock().get_mut(&session_id) {
                    entry.last_active = std::time::Instant::now();
                }
                for event in batch {
                    let wire = event_to_wire(event).expect("text and reasoning serialize");
                    if events.send_ephemeral(wire).is_err() {
                        return;
                    }
                }
                continue;
            }
            match link.begin_checkpoint(&cursor) {
                Ok(applying) => {
                    // Keep the reentrant lifecycle gate until this whole page
                    // commits. Graceful replacement waits for the checkpoint
                    // instead of abandoning a partially applied page.
                    page_owner = Some(lifecycle.lock());
                    checkpoint = Some((link, applying, cursor));
                    pending.extend(batch);
                    pending.push_back(DriverEvent::RuntimeEventCursorAdvanced(cursor));
                }
                Err(error) => {
                    report_stable_checkpoint_failure(&link, &events, session_id, runtime_id, error);
                    break;
                }
            }
            continue;
        }
        if matches!(&event, DriverEvent::RuntimeEventCursorAdvanced(_)) && stable.is_some() {
            if let Some((link, applying, cursor)) = checkpoint.take()
                && let Err(error) =
                    link.finish_checkpoint(&applying, &cursor, &mut task_state.lock())
            {
                report_stable_checkpoint_failure(&link, &events, session_id, runtime_id, error);
                break;
            }
            page_owner.take();
            continue;
        }

        let mut event = event;
        normalize_reasoning(&mut event, &mut pending_reasoning_newlines);
        #[cfg(test)]
        if let Some(applying) = lifecycles.event_applying.lock().clone() {
            applying(session_id, runtime_id);
        }
        if let DriverEvent::RichActivity(item) = &event
            && crate::model::is_context_compaction(item)
            && boss.is_boss_principal(session_id)
        {
            // Provider-reported compaction on a Boss principal is durable
            // lifecycle telemetry — the journal correlates it to the
            // generation and surfaces the incident.
            boss_rotation::record_boss_compaction_signal(
                &data_dir,
                session_id,
                Some(runtime_id),
                if item.failed {
                    waku_boss::rotation_oracle::CompactionStage::Failed
                } else if item.complete {
                    waku_boss::rotation_oracle::CompactionStage::Completed
                } else {
                    waku_boss::rotation_oracle::CompactionStage::Started
                },
                crate::boss_rotation::CompactionOrigin::ProviderAutonomous,
                crate::model::unix_time(),
            );
        }
        #[cfg(test)]
        if boss.is_boss_principal(session_id)
            && let Some(observation) = boss_rotation_driver_observation(
                session_id,
                runtime_id,
                boss_journal_generation(&boss, session_id),
                &event,
            )
            && let Some(observer) = lifecycles.rotation_observer.lock().clone()
        {
            observer(observation);
        }
        boss_continuity_note_event(&boss, &task_state, &task_store, session_id, &event);
        if let Some(entry) = sessions.lock().get_mut(&session_id) {
            entry.last_active = std::time::Instant::now();
        }
        // A provider exit that kills an open turn classifies the
        // employee's settle as an interruption — capture the flag before
        // either recorder retires the turn.
        let exited_mid_turn = matches!(&event, DriverEvent::ProcessExited)
            && (agent.has_open_turn(session_id) || {
                let mut state = task_state.lock();
                state
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == session_id)
                    .and_then(|session| {
                        task_store
                            .hydrate(session)
                            .ok()
                            .and_then(|()| session.active_turn_id())
                    })
                    .is_some()
            });
        // A settle the daemon itself ordered — a supervisor stop's
        // transcript write or a reconfigure's cancel — records the turn as
        // an intentional interruption, never a failure, and never settles
        // the employee's admission on it. A real process exit consumes the
        // flag too: the teardown it reports is its own settle. A stale
        // runtime's events never touch it — the flag belongs to the
        // runtime that currently owns the session.
        let intentional = !stale
            && matches!(&event, DriverEvent::TurnFinished { .. })
            && agent.take_daemon_interrupt(session_id);
        if !stale && matches!(&event, DriverEvent::ProcessExited) {
            agent.take_daemon_interrupt(session_id);
        }
        let owns_runtime = sessions
            .lock()
            .get(&session_id)
            .is_some_and(|entry| entry.runtime_id == runtime_id);
        let automation_settle = owns_runtime
            && !stale
            && matches!(
                &event,
                DriverEvent::TurnFinished { .. } | DriverEvent::ProcessExited
            )
            && automations.has_open_run(session_id);
        // Capture before the transcript recorder retires the turn.
        let automation_turn = if matches!(
            &event,
            DriverEvent::TurnFinished { .. } | DriverEvent::ProcessExited
        ) {
            let mut state = task_state.lock();
            state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .and_then(|session| {
                    task_store
                        .hydrate(session)
                        .ok()
                        .and_then(|()| session.active_turn_id())
                })
        } else {
            None
        };
        if !stale || automation_settle || stable.is_some() {
            // A genuinely-completed turn keeps its verdict; only a
            // cancel-issued settle writes the intentional interruption.
            let interrupted =
                intentional && matches!(&event, DriverEvent::TurnFinished { success: false, .. });
            let recorded = if interrupted {
                record_daemon_interrupt(&task_state, &task_store, session_id, None)
            } else {
                record_boss_event(&task_state, &task_store, session_id, &event)
            };
            if let Err(error) = recorded {
                eprintln!("could not record task settlement {session_id}: {error:#}");
                if let Some(link) = &stable {
                    report_stable_checkpoint_failure(link, &events, session_id, runtime_id, error);
                    break;
                }
            } else if !stale {
                if matches!(event, DriverEvent::TurnStarted) && boss.is_employee(session_id) {
                    let prompt = {
                        let state = task_state.lock();
                        state.sessions.iter().find(|session| session.id == session_id)
                            .and_then(|session| {
                                let turn = session.active_turn_id()?;
                                session.messages.iter().rev().find(|message| {
                                    message.turn_id == Some(turn)
                                        && message.role == crate::model::MessageRole::User
                                }).map(|message| message.id)
                            })
                    };
                    if let Some(prompt) = prompt
                        && let Err(error) = boss.clear_chat_blocker_after_reply(prompt, session_id)
                    {
                        eprintln!("could not clear the delivered Boss Chat blocker for {session_id}: {error:#}");
                    }
                }
                if let DriverEvent::TurnFinished { success, .. } = &event
                    && !interrupted
                    && boss.chat_coordinator_status(session_id).is_some()
                {
                    let reply = {
                        let state = task_state.lock();
                        state.sessions.iter().find(|session| session.id == session_id)
                            .and_then(|session| {
                                let turn = session.turns.last()?;
                                let prompt = session.messages.iter().find(|message| {
                                    message.turn_id == Some(turn.id) && message.role == crate::model::MessageRole::User
                                })?;
                                let text = if *success {
                                    session.messages.iter().rev().find(|message| {
                                        message.turn_id == Some(turn.id)
                                            && message.role == crate::model::MessageRole::Assistant
                                            && !message.hidden && !message.content.trim().is_empty()
                                    }).map(|message| message.visible_content().to_owned())
                                } else {
                                    Some("The Boss coordinator could not finish this turn.".to_owned())
                                };
                                Some((turn.id, prompt.id, turn.completed_at.unwrap_or(turn.started_at), text))
                            })
                    };
                    if let Some((turn, prompt, at, text)) = reply
                        && boss.settle_chat_coordinator_turn(session_id, turn, prompt, at, *success, text).is_err()
                    {
                        eprintln!("could not record Boss Chat coordinator result {turn}");
                    }
                }
                if stable.is_none() && stream_projection_event(&event) {
                    let mut last = lifecycles.stream_checkpoint.lock();
                    if last.is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(1)) {
                        *last = Some(std::time::Instant::now());
                        if let Err(error) = task_store.save(&mut task_state.lock()) {
                            eprintln!("could not checkpoint task streams: {error:#}");
                        }
                    }
                }
                let _ = super::instruction_pins::capture_boss_instruction_event(
                    &lifecycles.admission,
                    &boss,
                    &task_state,
                    &task_store,
                    session_id,
                    &event,
                );
                // A settled Counsel answer is what wakes the separate
                // recommendation turn — Jev judges `answered` inside the
                // hook, off the event pump.
                if matches!(&event, DriverEvent::TurnFinished { success: true, .. })
                    && boss.is_counsel(session_id)
                    && let Some(backend) = auto_prompts.backend()
                {
                    backend.capture_counsel_answer_settled(session_id, events.clone());
                }
            }
        }
        // A chain attempt whose session stopped for input — a permission
        // wait or an unanswered ask — is unsealed but no longer executing:
        // the observation reports the wait, never a verdict.
        if !stale
            && managed
            && matches!(
                &event,
                DriverEvent::Permission { .. } | DriverEvent::UserInputRequested { .. }
            )
        {
            chain_exec::observe_chain_idle(&boss, session_id);
        }
        let plan_gate = sessions
            .lock()
            .get(&session_id)
            .and_then(|entry| entry.plan_gate.clone());
        if intentional && let Some(gate) = &plan_gate {
            gate.interrupt_delivery();
        }
        let gate_consumed = plan_gate.as_ref().is_some_and(|gate| gate.observe(&event));
        let rejected_counsel_handoff = match &event {
            DriverEvent::SteerRejected { message, .. } if !stale && boss.is_boss(session_id) => {
                boss.document().counsel.session_id.filter(|counsel| {
                    agent.has_pending_steer_matching(session_id, |entry| {
                        entry.sender == Some(*counsel)
                            && entry
                                .prompt
                                .starts_with(super::counsel::DIRECT_HANDOFF_PREFIX)
                            && entry.transport.as_deref() == Some(message.as_str())
                    })
                })
            }
            _ => None,
        };
        let rejected_steer = if stale {
            None
        } else {
            agent.note_driver_event(session_id, &event)
        };
        if !stale && owns_runtime {
            automations.note_driver_event(session_id, automation_turn, &event);
        }
        if let DriverEvent::TurnFinished { success, .. } = &event
            && !boss.is_managed(session_id)
        {
            auto_prompts.note_turn_finished(session_id, *success);
        }
        let event = match event {
            DriverEvent::Connected { provider_cursor } => {
                // The daemon keeps its own copy of the resume cursor so
                // thread-id resolution and cold starts work even when no
                // client ever saves the task.
                record_provider_cursor(&task_state, &task_store, session_id, &provider_cursor);
                // A reported cursor makes this runtime evictable — the next
                // prompt can rebuild it even if the catalog row has since
                // been skeletonized by the transcript window.
                if provider_cursor.is_some()
                    && let Some(entry) = sessions.lock().get_mut(&session_id)
                    && entry.runtime_id == runtime_id
                {
                    entry.resumable = true;
                }
                DriverEvent::Connected { provider_cursor }
            }
            DriverEvent::ConfigActivated {
                generation,
                revision,
                boundary,
                provider,
                model,
                reasoning_effort,
            } => {
                // Preserve the effective event verbatim, and persist only
                // its replay mark. User metadata owns the selected settings.
                record_config_activation(
                    &task_state,
                    &task_store,
                    session_id,
                    ConfigActivation {
                        generation,
                        revision,
                    },
                );
                DriverEvent::ConfigActivated {
                    generation,
                    revision,
                    boundary,
                    provider,
                    model,
                    reasoning_effort,
                }
            }
            DriverEvent::SteerAccepted { message, .. } => {
                let steer = agent.take_pending_steer(session_id, &message);
                // An enveloped steer echoes the envelope; the transcript and
                // attached clients show the sender's own words.
                let message = steer
                    .as_ref()
                    .filter(|steer| steer.transport.is_some())
                    .map(|steer| steer.prompt.clone())
                    .unwrap_or(message);
                let sent_by_task = steer.as_ref().and_then(|steer| steer.sender);
                let hidden = steer
                    .as_ref()
                    .is_some_and(|steer| steer.hidden || steer.context.is_some());
                let report_trigger = steer
                    .as_ref()
                    .and_then(|steer| steer.report_trigger.clone());
                if let Some(sender) = sent_by_task {
                    record_agent_steer(
                        &task_state,
                        &task_store,
                        session_id,
                        &message,
                        sender,
                        hidden,
                        report_trigger.clone(),
                        steer.as_ref().and_then(|steer| steer.queued_id),
                    );
                }
                // The agent-surface instruction composes into every context
                // steer while it is owed, so any accepted context steer
                // delivered it; a rejection leaves it pending to retry.
                if steer.as_ref().is_some_and(|steer| steer.context.is_some()) {
                    agent.mark_surface_announced(session_id);
                    // A pending parent-index or project-memory carry
                    // settles with the steer that shipped it.
                    agent.mark_parent_index_delivered(session_id);
                    agent.mark_memory_delivered(session_id);
                }
                let submission_id = steer.as_ref().and_then(|steer| {
                    steer.submission_id.or_else(|| {
                        // A human composer prompt drained into a parked turn
                        // carries its identity on the daemon-owned queue entry.
                        steer.queued_id.filter(|_| {
                            !hidden && steer.sender.is_none() && steer.report_trigger.is_none()
                        })
                    })
                });
                if let Some(submission_id) = submission_id
                    && let Err(error) = record_accepted_user_steer(
                        &task_state,
                        &task_store,
                        session_id,
                        submission_id,
                        &message,
                    )
                {
                    eprintln!(
                        "could not settle Boss steer submission {submission_id} for {session_id}: {error:#}"
                    );
                }
                // A queued Boss Chat reply can reach an open turn as a steer.
                if !stale
                    && owns_runtime
                    && let Some(reply) = steer.as_ref().and_then(|steer| steer.queued_id)
                    && boss.is_employee(session_id)
                    && let Err(error) = boss.clear_chat_blocker_after_reply(reply, session_id)
                {
                    eprintln!("could not clear the delivered Boss Chat blocker for {session_id}: {error:#}");
                }
                // A queue-drained prompt folded into the parked turn: its
                // mirrored chip's wait is over even when the steer carried
                // no sender (an automation run) to attribute. The echo can
                // land on a retired Boss chat after the carry moved the
                // chip to the successor — unmirror across the lineage so
                // the parked copy cannot drain as a second report.
                if let Some(queued_id) = steer.as_ref().and_then(|steer| steer.queued_id) {
                    for target in boss_rotation::boss_lineage_ids(
                        &data_dir.join("boss/rotation.json"),
                        session_id,
                    ) {
                        let removed = unmirror_agent_queued_prompt(
                            &task_state,
                            &task_store,
                            target,
                            queued_id,
                        )
                        .unwrap_or(false);
                        if removed && sessions.lock().contains_key(&target) {
                            send_agent_queue_changed(&task_state, &events, target);
                        }
                    }
                }
                DriverEvent::SteerAccepted {
                    submission_id,
                    message,
                    sent_by_task,
                    hidden,
                    report_trigger,
                }
            }
            DriverEvent::SteerRejected {
                message,
                reason,
                reason_i18n,
                ..
            } => {
                // A daemon-injected context steer is the daemon's own
                // delivery — swallow the rejection so no client surfaces it;
                // the session stays eligible and the next prompt retries.
                if rejected_steer
                    .as_ref()
                    .is_some_and(|steer| steer.context.is_some())
                {
                    continue;
                }
                if let Some(counsel) = rejected_counsel_handoff {
                    let notice = format!(
                        "Boss's provider rejected the live handoff: {reason}. The instruction remains queued for delivery."
                    );
                    let saved = (|| -> anyhow::Result<()> {
                        let mut state = task_state.lock();
                        let session = state
                            .session_mut(counsel)
                            .ok_or_else(|| anyhow!("Counsel chat is unavailable"))?;
                        task_store.hydrate(session)?;
                        session.push_message(crate::model::MessageRole::System, notice);
                        task_store.save(&mut state)?;
                        Ok(())
                    })();
                    if let Err(error) = saved {
                        eprintln!("could not record the rejected Counsel handoff: {error:#}");
                    } else if let Some(backend) = auto_prompts.backend() {
                        backend.notify_task_state();
                    }
                }
                if rejected_steer
                    .as_ref()
                    .is_some_and(|steer| steer.queued_id.is_some())
                {
                    send_agent_queue_changed(&task_state, &events, session_id);
                    continue;
                }
                // An enveloped steer echoes the envelope; a surfaced
                // rejection names the sender's own words.
                let message = rejected_steer
                    .as_ref()
                    .filter(|steer| steer.transport.is_some())
                    .map(|steer| steer.prompt.clone())
                    .unwrap_or(message);
                DriverEvent::SteerRejected {
                    submission_id: rejected_steer
                        .as_ref()
                        .and_then(|steer| steer.submission_id),
                    message,
                    reason,
                    reason_i18n,
                    hidden: rejected_steer.as_ref().is_some_and(|steer| steer.hidden),
                }
            }
            event => event,
        };
        // A finished turn frees the session for the next queued prompt; a
        // `connected` greeting means a freshly (re)started runtime is idle,
        // so prompts queued while it was down deliver now.
        let drains_queue = matches!(
            &event,
            DriverEvent::TurnFinished { .. } | DriverEvent::Connected { .. }
        );
        // A settled turn is the freshness trigger for the workspace index so
        // a later on-demand map request sees the changes from this turn.
        if matches!(&event, DriverEvent::TurnFinished { .. }) {
            let cwd = repo_maps.0.lock().sessions.get(&session_id).cloned();
            if let Some(cwd) = cwd {
                spawn_repo_map_refresh(&repo_maps, cwd);
            }
        }
        let process_exited = matches!(&event, DriverEvent::ProcessExited);
        // Per-token deltas and streaming process output never enter the
        // replay journal: journaled they saturated each runtime's 2048-event
        // window and could leave a reconnecting client's bounded queue at
        // the subscriber cap — one broadcast short of a silent kick. A
        // subscriber that missed them reconciles from the session snapshot.
        let ephemeral = matches!(
            &event,
            DriverEvent::TextItem(_)
                | DriverEvent::TextDelta(_)
                | DriverEvent::ReasoningDelta(_)
                | DriverEvent::BackgroundWork(BackgroundWorkEvent::OutputDelta { .. })
        );
        let settled = matches!(
            &event,
            DriverEvent::TurnFinished { .. } | DriverEvent::ProcessExited
        );
        let settle = if settled {
            Some(match &event {
                DriverEvent::ProcessExited => waku_protocol::boss::EmployeeSettle::ProcessExited {
                    mid_turn: exited_mid_turn,
                },
                _ => waku_protocol::boss::EmployeeSettle::TurnFinished,
            })
        } else {
            None
        };
        let mut wire = event_to_wire(event).unwrap_or_else(|error| {
            WireDriverEvent::new(
                "error",
                Value::String(format!("could not encode daemon event: {error}")),
            )
        });
        if wire.kind == "turnStarted" {
            let state = task_state.lock();
            if let Some(turn) = state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .and_then(|session| session.turns.last())
            {
                wire.payload = serde_json::json!({ "turn": turn });
            }
        }
        if settled && events.needs_settlement_snapshot() {
            let state = task_state.lock();
            if let Some(session) = state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
            {
                if !wire.payload.is_object() {
                    wire.payload = serde_json::json!({});
                }
                wire.payload["taskSnapshot"] =
                    serde_json::to_value(session).expect("task snapshots are serializable");
            }
        }
        let delivered = if ephemeral {
            events.send_ephemeral(wire)
        } else {
            events.send(wire)
        };
        if delivered.is_err() {
            break;
        }
        if gate_consumed {
            // A blocked attempt's cancelled-turn settle is not employee
            // completion: the gate retained the brief with a recoverable
            // failure, so queue drains and expiry must not run on it.
            continue;
        }
        // A parked prompt is unfinished work — an employee whose queue is
        // still full drains it into new turns instead of expiring, and the
        // settle only fires once the queue runs dry. The orphan case — a
        // provider exit, a marked stop, a failed delivery — still expires
        // with the leftovers counted as `parkedWork`.
        let mut keeps_working = false;
        if !stale
            && !agent.user_stopped(session_id)
            && matches!(
                settle,
                Some(waku_protocol::boss::EmployeeSettle::TurnFinished)
            )
            && boss.is_employee(session_id)
            && !boss
                .employee(session_id)
                .is_some_and(|employee| employee.workspace_transition)
        {
            rehydrate_agent_queue(&agent, &task_state, &task_store, session_id);
            while let Some(entry) = agent.pop_queued(session_id) {
                if automation_prompt_waiting(
                    session_id,
                    entry.queued_id,
                    &agent,
                    &task_state,
                    &task_store,
                    &automations,
                ) || agent.is_working(session_id)
                    || employee_update_streaming(session_id, entry.sender, &agent, &boss)
                {
                    // A fresh turn opened while the queue drained — the
                    // rest waits for its finish like any other queued
                    // prompt.
                    agent.requeue_front(session_id, entry);
                    keeps_working = true;
                    break;
                }
                match deliver_agent_prompt(
                    session_id,
                    &driver,
                    entry,
                    &events,
                    &agent,
                    &auto_prompts,
                    &task_state,
                    &task_store,
                    &boss,
                    &automations,
                    &boss_rotation::boss_lineage_ids(
                        &data_dir.join("boss/rotation.json"),
                        session_id,
                    ),
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        keeps_working = true;
                        break;
                    }
                    Err(error) => {
                        eprintln!(
                            "goddard-daemon could not deliver a queued employee prompt for task {session_id}: {error:#}"
                        );
                        break;
                    }
                }
                keeps_working = true;
            }
        }
        if !keeps_working
            && !stale
            && !intentional
            && let Some(settle) = settle
        {
            boss.note_settled(session_id, runtime_id, settle);
        }
        if drains_queue && !stale && !boss.is_employee(session_id) {
            // A restarted daemon rebuilt no in-memory queue — the session
            // document's mirrored entries are the surviving record.
            rehydrate_agent_queue(&agent, &task_state, &task_store, session_id);
            while let Some(entry) = agent.pop_queued(session_id) {
                if agent.user_stopped(session_id)
                    || automation_prompt_waiting(
                        session_id,
                        entry.queued_id,
                        &agent,
                        &task_state,
                        &task_store,
                        &automations,
                    )
                    || automatic_counsel_waiting(
                        session_id,
                        &entry,
                        &boss,
                        &task_state,
                        &task_store,
                    )
                    || (entry.is_plan_finalization()
                        && agent.has_open_turn(session_id)
                        && !driver.supports_steer())
                    || (!entry.is_plan_finalization()
                        && (boss_notification_waiting(session_id, &agent, &boss, &task_state)
                            || agent.is_working(session_id)
                            || employee_update_streaming(session_id, entry.sender, &agent, &boss)))
                {
                    // A turn started while the queue drained — a human
                    // prompt, or a provider-side wake. Queue-mode messages
                    // wait for the finish rather than steer mid-turn.
                    agent.requeue_front(session_id, entry);
                    break;
                }
                match deliver_agent_prompt(
                    session_id,
                    &driver,
                    entry,
                    &events,
                    &agent,
                    &auto_prompts,
                    &task_state,
                    &task_store,
                    &boss,
                    &automations,
                    &boss_rotation::boss_lineage_ids(
                        &data_dir.join("boss/rotation.json"),
                        session_id,
                    ),
                ) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        eprintln!(
                            "goddard-daemon could not deliver a queued agent prompt for task {session_id}: {error:#}"
                        );
                        break;
                    }
                }
            }
        }
        if process_exited {
            // The terminal event retires this forwarder before another marker
            // can arrive. Commit its replay page before removing the runtime.
            if let Some((link, applying, cursor)) = checkpoint.take()
                && let Err(error) =
                    link.finish_checkpoint(&applying, &cursor, &mut task_state.lock())
            {
                report_stable_checkpoint_failure(&link, &events, session_id, runtime_id, error);
                break;
            }
            // Remove and clear under the registration lock: a replacement
            // cannot register between the ownership check and cleanup.
            let removed = {
                let mut sessions = sessions.lock();
                if sessions
                    .get(&session_id)
                    .is_some_and(|entry| entry.runtime_id == runtime_id)
                {
                    let removed = sessions.remove(&session_id);
                    agent.clear_session(session_id);
                    repo_maps.0.lock().sessions.remove(&session_id);
                    removed
                } else {
                    None
                }
            };
            events
                .for_session(session_id, runtime_id)
                .end_session_runtime();
            drop_detached(removed);
            break;
        }
    }
}

/// Leave the provider alive and its events unacknowledged on a local write
/// failure. Only pages with possible external effects require reconciliation.
fn report_stable_checkpoint_failure(
    link: &crate::stable_runtime::StableLink,
    events: &EventSink,
    session_id: Uuid,
    runtime_id: Uuid,
    error: anyhow::Error,
) {
    link.fail_checkpoint();
    let message = format!(
        "Stable-runtime transcript checkpoint failed; event application is stopped: {error:#}"
    );
    eprintln!("goddard-daemon: {session_id}: {message}");
    if let Ok(wire) = event_to_wire(DriverEvent::Error(message)) {
        let _ = events.for_session(session_id, runtime_id).send(wire);
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[test]
    fn submitted_attachments_survive_reload_without_a_composer_save() {
        use crate::model::MessageAttachment;
        let root = std::env::temp_dir().join(format!("attachment reload {}", Uuid::new_v4()));
        let (backend, session_id) = super::super::tests::surface_test_backend(&root);
        let stored = backend
            .attachments
            .import(
                "Screenshot 2026-11-06 at 11.49.19.png",
                waku_protocol::attachments::AttachmentUpload::File {
                    data_base64: "aW1hZ2UgYnl0ZXM=".to_owned(),
                },
            )
            .unwrap();
        let attachment = MessageAttachment {
            mention: stored.path.to_string_lossy().into_owned(),
            path: stored.path,
            name: stored.name,
            is_dir: false,
            is_image: true,
            blob_reference: Some(stored.reference),
            pasted_text_preview: None,
            session_id: None,
        };
        let message_id = Uuid::new_v4();
        let prompt = format!("what changes do you propose? @{}", attachment.mention);
        let submitted = DriverEvent::PromptSubmitted {
            message: prompt.clone(),
            turn_id: Uuid::new_v4(),
            message_id,
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
            reference_context: None,
        };
        record_event_with_prompt(
            &backend.task_state,
            &backend.task_store,
            session_id,
            &submitted,
            std::slice::from_ref(&attachment),
            None,
        )
        .unwrap();
        // A later text-only echo must keep the durable attachment record.
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            session_id,
            &submitted,
        )
        .unwrap();
        let reopened = StateStore::daemon(root.join("app.db"));
        let restored = reopened.load_session_detail(session_id).unwrap().unwrap();
        let message = restored
            .messages
            .iter()
            .find(|m| m.id == message_id)
            .unwrap();
        assert_eq!(message.content, prompt);
        assert_eq!(message.visible_content(), "what changes do you propose?");
        assert_eq!(message.attachments, vec![attachment.clone()]);
        assert_eq!(
            backend
                .attachments
                .read_file(
                    attachment.blob_reference.as_deref().unwrap(),
                    &message.attachments[0].path,
                )
                .unwrap(),
            b"image bytes"
        );

        // A follower may have only text, with or without a display override.
        for display_content in [None, Some("what changes do you propose?".to_owned())] {
            let mut follower = restored.clone();
            let message = follower
                .messages
                .iter_mut()
                .find(|m| m.id == message_id)
                .unwrap();
            message.display_content = display_content;
            message.attachments.clear();
            preserve_task_view_projection(&restored, &mut follower);
            assert_eq!(
                follower.messages.last().unwrap().attachments,
                vec![attachment.clone()]
            );
            assert_eq!(
                follower.messages.last().unwrap().visible_content(),
                "what changes do you propose?"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
