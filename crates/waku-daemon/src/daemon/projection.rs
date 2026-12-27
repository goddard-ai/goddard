use super::*;

/// A project switch is a single user edit. Stable runtimes and filtered
/// views own different transcript projections, but both must retain the
/// provider history and the new status row together with the checkout.
pub(super) fn apply_project_switch(existing: &mut AgentSession, incoming: &AgentSession) -> bool {
    use crate::model::{MessageRole, SessionWorkspace, TranscriptNotice, TranscriptNoticeStatus};
    if !incoming.detail_loaded
        || incoming.metadata_revision != existing.metadata_revision
        || incoming.history_generation != existing.history_generation
        || incoming.project_id == existing.project_id
        || !matches!(incoming.workspace, SessionWorkspace::Local)
        || !incoming
            .workspace_move
            .as_ref()
            .is_some_and(|change| change.project_switch)
        || existing.metadata_revision >= i64::MAX as u64
    {
        return false;
    }
    let Some(marker) = incoming.messages.iter().rev().find(|row| {
        row.role == MessageRole::System
            && matches!(
                row.notice,
                Some(TranscriptNotice::Status {
                    kind: TranscriptNoticeStatus::ProjectSwitched
                })
            )
    }) else {
        return false;
    };
    if existing.messages.iter().any(|row| row.id == marker.id) {
        return false;
    }
    existing.project_id = incoming.project_id;
    existing.workspace = SessionWorkspace::Local;
    existing.workspace_moved_from = None;
    existing.workspace_move.clone_from(&incoming.workspace_move);
    existing.metadata_revision += 1;
    existing.updated_at = existing.updated_at.max(incoming.updated_at);
    existing.push_notice_message(
        MessageRole::System,
        marker.content.clone(),
        TranscriptNotice::Status {
            kind: TranscriptNoticeStatus::ProjectSwitched,
        },
    );
    true
}

/// A filtered client's transcript can be intentionally incomplete. Keep the
/// daemon's provider projection while accepting ordinary client-owned fields
/// through the existing save/metadata rules.
pub(super) fn preserve_task_view_projection(existing: &AgentSession, incoming: &mut AgentSession) {
    use crate::model::{MessageRole, SessionWorkspace};
    // A UI save captured during preparation may arrive after the worker
    // registered its checkout. NewWorktree is draft intent, never a move
    // away from an assigned workspace, even if the transcript cursor is current.
    if matches!(incoming.workspace, SessionWorkspace::NewWorktree { .. })
        && matches!(existing.workspace, SessionWorkspace::Worktree { .. })
    {
        incoming.workspace.clone_from(&existing.workspace);
    }
    let presentations: HashMap<_, _> = incoming
        .messages
        .iter()
        .map(|message| (message.id, message))
        .collect();
    let mut messages = existing.messages.clone();
    for message in &mut messages {
        // Landing settles its existing progress row. Accept the terminal
        // banner once; a delayed progress save must never restore the old text.
        if message.role == MessageRole::System
            && message.turn_id.is_none()
            && message.notice.is_none()
            && let Some(completed) = presentations.get(&message.id)
            && completed.role == MessageRole::System
            && completed.turn_id.is_none()
            && matches!(
                completed.notice,
                Some(crate::model::TranscriptNotice::Landed { .. })
            )
        {
            message.content.clone_from(&completed.content);
            message.notice.clone_from(&completed.notice);
        }
        if message.role == MessageRole::User
            && let Some(presentation) = presentations.get(&message.id)
            && presentation.role == message.role
            && presentation.content == message.content
            && (presentation.display_content.is_some()
                || !presentation.attachments.is_empty()
                || !presentation.atoms.is_empty())
        {
            message
                .display_content
                .clone_from(&presentation.display_content);
            if !presentation.attachments.is_empty() {
                message.attachments.clone_from(&presentation.attachments);
            }
            message.atoms.clone_from(&presentation.atoms);
        }
    }
    let mut turns = existing.turns.clone();
    let mut preparation_failures = HashSet::new();
    for turn in &mut turns {
        if turn.status == TurnStatus::Running
            && !turn.provider_turn_started
            && let Some(failed) = incoming.turns.iter().find(|candidate| {
                candidate.id == turn.id
                    && !candidate.provider_turn_started
                    && candidate.status != TurnStatus::Running
            })
        {
            preparation_failures.insert(turn.id);
            turn.status = failed.status;
            turn.interruption = failed.interruption;
            turn.completed_at = failed.completed_at;
        }
    }
    messages.extend(
        incoming
            .messages
            .iter()
            .filter(|message| {
                message.notice.is_some()
                    && message
                        .turn_id
                        .is_some_and(|id| preparation_failures.contains(&id))
                    && !messages.iter().any(|known| known.id == message.id)
            })
            .cloned()
            .collect::<Vec<_>>(),
    );
    // Preparing a prompt captures its starting checkpoint before dispatch.
    // Keep that new human intent, but never resurrect an already known turn.
    if existing.active_turn_id().is_none()
        && let Some(turn) = incoming.turns.last().filter(|turn| {
            turn.status == TurnStatus::Running
                && !turn.provider_turn_started
                && !existing.turns.iter().any(|known| known.id == turn.id)
        })
        && let Some(prompt) = incoming
            .messages
            .iter()
            .find(|message| message.turn_id == Some(turn.id) && message.role == MessageRole::User)
        && !existing
            .queued_messages
            .iter()
            .any(|queued| queued.durable && queued.id == prompt.id)
    {
        turns.push(turn.clone());
        messages.push(prompt.clone());
    }
    let known: HashSet<_> = messages.iter().map(|message| message.id).collect();
    // Workspace/provider changes and other client-authored notices are
    // append-only presentation. They cannot replace provider output.
    messages.extend(
        incoming
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::System && !known.contains(&message.id))
            .cloned(),
    );
    incoming.messages = messages;
    incoming.turns = turns;
    incoming
        .transcript_blocks
        .clone_from(&existing.transcript_blocks);
    incoming.runtime_event_cursor = existing.runtime_event_cursor;
    incoming.antigravity_acp |= existing.antigravity_acp;
    if incoming.provider == existing.provider {
        incoming
            .provider_cursor
            .clone_from(&existing.provider_cursor);
        incoming.context_usage.clone_from(&existing.context_usage);
        incoming
            .available_commands
            .clone_from(&existing.available_commands);
    }
    if !incoming
        .thread_goal
        .as_ref()
        .is_some_and(|goal| goal.managed_id.is_some())
    {
        incoming.thread_goal.clone_from(&existing.thread_goal);
    }
    if preparation_failures.is_empty() {
        incoming.status = existing.status;
    }
    incoming.last_reply_at = existing.last_reply_at;
    incoming.updated_at = incoming.updated_at.max(existing.updated_at);
}

/// Queued tickets carry the requested selection before dispatch moves provider
/// cursors. Project it to clients without changing the runtime's stored pair.
pub(super) fn project_employee_selection(
    session: &mut AgentSession,
    employee: Option<&waku_protocol::boss::BossEmployee>,
) {
    use waku_protocol::boss::EmployeeLifecycle;
    if let Some(employee) = employee
        && matches!(
            employee.lifecycle(),
            EmployeeLifecycle::Queued | EmployeeLifecycle::Dispatching
        )
        && let Some(ticket) = &employee.ticket
    {
        session.provider = ticket.provider;
        session.model = Some(ticket.model.clone());
        session
            .reasoning_effort
            .clone_from(&ticket.reasoning_effort);
    }
}

pub(super) fn session_projection_precedes(
    existing: &AgentSession,
    incoming: &AgentSession,
    active_runtime_id: Option<Uuid>,
) -> bool {
    let existing_cursor = existing.runtime_event_cursor;
    let incoming_cursor = incoming.runtime_event_cursor;
    if let Some(active_runtime_id) = active_runtime_id {
        let existing_is_active =
            existing_cursor.is_some_and(|cursor| cursor.runtime_id == active_runtime_id);
        let incoming_is_active =
            incoming_cursor.is_some_and(|cursor| cursor.runtime_id == active_runtime_id);
        if existing_is_active != incoming_is_active {
            return existing_is_active;
        }
    }
    match (existing_cursor, incoming_cursor) {
        (Some(existing), Some(incoming))
            if existing.runtime_id == incoming.runtime_id && existing.epoch == incoming.epoch =>
        {
            incoming.sequence < existing.sequence
        }
        (Some(_), None) if existing.status.is_busy() => true,
        _ => incoming.updated_at < existing.updated_at,
    }
}

/// Rebuilds the complete session behind an incremental save: the wire
/// entry's scalars plus the stored prefix its tail claims. The prefix comes
/// from the resident session when loaded, else from the stored row read
/// before the merge lock. A tail whose prefix cannot be verified degrades
/// the entry to a skeleton — the merge then touches list columns only, and
/// the client's next full save heals the detail.
pub(super) fn splice_session_tail(
    sessions: &[AgentSession],
    bases: &mut HashMap<Uuid, AgentSession>,
    session: &mut AgentSession,
    tail: SessionDetailTail,
) {
    let messages_from = tail.messages_from as usize;
    let blocks_from = tail.transcript_blocks_from as usize;
    let verified = |base: &AgentSession| {
        base.messages.len() >= messages_from
            && base.transcript_blocks.len() >= blocks_from
            && detail_prefix_signature(
                &base.messages[..messages_from],
                &base.transcript_blocks[..blocks_from],
            ) == tail.prefix_signature
    };

    if let Some(resident) = sessions
        .iter()
        .find(|resident| resident.id == tail.session_id && resident.detail_loaded)
    {
        if verified(resident) {
            let mut messages = resident.messages[..messages_from].to_vec();
            messages.append(&mut session.messages);
            let mut blocks = resident.transcript_blocks[..blocks_from].to_vec();
            blocks.append(&mut session.transcript_blocks);
            session.messages = messages;
            session.transcript_blocks = blocks;
            return;
        }
        degrade_tail_session(session);
        return;
    }

    match bases.remove(&tail.session_id) {
        // No claimed prefix — the wire detail is already complete.
        _ if messages_from == 0 && blocks_from == 0 => {}
        Some(mut base) if verified(&base) => {
            base.messages.truncate(messages_from);
            base.messages.append(&mut session.messages);
            base.transcript_blocks.truncate(blocks_from);
            base.transcript_blocks
                .append(&mut session.transcript_blocks);
            session.messages = base.messages;
            session.transcript_blocks = base.transcript_blocks;
        }
        _ => degrade_tail_session(session),
    }
}

/// Keeps a full-detail save from resurrecting payloads an archive-detail
/// prune stripped: a client that hydrated the session before the sweep can
/// still hold them, and adopting its detail verbatim would write them back.
/// Unarchiving clears the marker instead — a live session accrues payloads
/// again from that point on.
pub(super) fn honor_details_pruned(existing: &AgentSession, incoming: &mut AgentSession) {
    if incoming.archived_at.is_some() {
        if existing.details_pruned || incoming.details_pruned {
            incoming.prune_transcript_payloads();
        }
    } else {
        incoming.details_pruned = false;
    }
}

/// Marks a tail-sent session as a skeleton so the merge updates only its list
/// columns, leaving the stored transcript untouched until a full save lands.
pub(super) fn degrade_tail_session(session: &mut AgentSession) {
    session.detail_loaded = false;
    session.messages.clear();
    session.transcript_blocks.clear();
    session.turns.clear();
    session.queued_messages.clear();
}

/// Applies the fields a list projection legitimately carries.
///
/// A skeleton's transcript and cursors are placeholders — only its column
/// values are real, and only while the projection is at least as new as what
/// is stored. `workspace` is a column too, but it is not merged here: a
/// client's copy may predate a move the daemon already recorded, and the
/// stored row stays authoritative either way. `status` is skipped while the
/// daemon owns a live runtime for the session: busy state belongs to that
/// runtime, not to a client's possibly-stale row. Returns whether anything
/// was applied.
pub(super) fn merge_session_list_columns(
    existing: &mut AgentSession,
    incoming: AgentSession,
    has_active_runtime: bool,
) -> bool {
    if incoming.updated_at < existing.updated_at {
        return false;
    }
    let configuration = waku_protocol::task_metadata::TaskMetadataEdit::capture(
        waku_protocol::task_metadata::TaskMetadataField::Configuration,
        if incoming.metadata_revision >= existing.metadata_revision {
            &incoming
        } else {
            existing
        },
    );
    existing.metadata_revision = existing.metadata_revision.max(incoming.metadata_revision);
    existing.title = incoming.title;
    // Placeholder provenance lives in detail, not SQLite list columns.
    // A list-only save can invalidate it by changing the title, but cannot
    // supply a replacement value.
    existing.auto_title_is_prompt &= existing.auto_title == incoming.auto_title;
    existing.auto_title = incoming.auto_title;
    existing.agent_rename_allowed = incoming.agent_rename_allowed;
    existing.project_id = incoming.project_id;
    existing.config_activation = existing.config_activation.max(incoming.config_activation);
    if !has_active_runtime {
        existing.status = incoming.status;
    }
    existing.created_at = incoming.created_at;
    existing.updated_at = incoming.updated_at;
    existing.last_reply_at = existing.last_reply_at.max(incoming.last_reply_at);
    existing.archived_at = incoming.archived_at;
    existing.pinned_at = incoming.pinned_at;
    existing.dormant_at = incoming.dormant_at;
    existing.dormant_exempt_until = incoming.dormant_exempt_until;
    existing.landed_at = existing.landed_at.or(incoming.landed_at);
    existing.work_activity = existing.work_activity.max(incoming.work_activity);
    // Set once at creation and never mutated, but a skeleton merge should
    // still carry it: the daemon's cascade reads it without hydrating.
    existing.side_chat_of = incoming.side_chat_of;
    // The stamp is monotonic; a client's older copy must not clear it.
    existing.boss_managed |= incoming.boss_managed;
    // Same daemon-owned monotonic rule for the planning marker.
    if existing.planning.is_none() {
        existing.planning = incoming.planning;
    }
    configuration.apply(existing);
    true
}

pub(super) fn merge_stale_session_metadata(existing: &mut AgentSession, incoming: AgentSession) {
    existing.work_activity = existing.work_activity.max(incoming.work_activity);
    let revision = existing.metadata_revision.max(incoming.metadata_revision);
    let configuration = waku_protocol::task_metadata::TaskMetadataEdit::capture(
        waku_protocol::task_metadata::TaskMetadataField::Configuration,
        if incoming.metadata_revision >= existing.metadata_revision {
            &incoming
        } else {
            existing
        },
    );
    if incoming.updated_at >= existing.updated_at {
        // A confirmed move's first prompt consumes its notice. Stable chats
        // keep daemon-owned transcripts but still owe this client-owned edit.
        if incoming.detail_loaded
            && incoming.metadata_revision >= existing.metadata_revision
            && incoming.workspace == existing.workspace
            && incoming.workspace_moved_from.is_none()
        {
            existing.workspace_moved_from = None;
            if incoming.project_id == existing.project_id && incoming.workspace_move.is_none() {
                existing.workspace_move = None;
            }
        }
        existing.metadata_revision = existing.metadata_revision.max(incoming.metadata_revision);
        existing.title = incoming.title;
        existing.agent_rename_allowed = incoming.agent_rename_allowed;
        existing.project_id = incoming.project_id;
        existing.config_activation = existing.config_activation.max(incoming.config_activation);
        // Skeletons carry the default access mode, not an explicit edit.
        if incoming.detail_loaded {
            existing.runtime_mode = incoming.runtime_mode;
        }
        existing.service_tier = incoming.service_tier;
        existing.context_window = incoming.context_window;
        existing.agent_preset = incoming.agent_preset;
        existing.updated_at = incoming.updated_at;
        existing.last_reply_at = incoming.last_reply_at.or(existing.last_reply_at);
        // Managed archive transitions are daemon-owned — rotation retires a
        // Boss chat, a resume unarchives an employee — so a stale client copy
        // may never clear the stamp, only adopt it.
        existing.archived_at = existing.archived_at.or(incoming.archived_at);
        existing.pinned_at = incoming.pinned_at;
        existing.dormant_at = incoming.dormant_at;
        existing.dormant_exempt_until = incoming.dormant_exempt_until;
        existing.landed_at = existing.landed_at.or(incoming.landed_at);
    }
    // The stamp is monotonic; a client's older copy must not clear it.
    existing.boss_managed |= incoming.boss_managed;
    // Planning metadata is daemon-owned too: adopt a marker the daemon
    // copy lacks, never replace or unfreeze one it holds.
    match (&mut existing.planning, incoming.planning) {
        (None, incoming) => existing.planning = incoming,
        (Some(current), Some(incoming)) => current.absorb(&incoming),
        (Some(_), None) => {}
    }
    if incoming.detail_loaded {
        // A detail-loaded projection carries the client's queue edits:
        // every save of a managed session lands here, so a user-owned
        // entry missing from `incoming` was removed, and keeping it would
        // resurrect the chip on the next hydration. Skeletons cleared
        // their queue without seeing it, and agent-owned mirrors stay
        // daemon-owned either way.
        existing.queued_messages.retain(|queued| {
            queued.is_agent_owned()
                || queued.durable
                || incoming
                    .queued_messages
                    .iter()
                    .any(|candidate| candidate.id == queued.id)
        });
    }
    for queued in incoming.queued_messages {
        // Client saves never create daemon-owned entries: a mirrored agent
        // prompt absent from the daemon's copy was delivered or cancelled,
        // and re-adding it would resurrect — then re-deliver — the prompt.
        if queued.is_agent_owned() || queued.durable {
            continue;
        }
        if !existing
            .queued_messages
            .iter()
            .any(|candidate| candidate.id == queued.id)
        {
            existing.queued_messages.push(queued);
        }
    }
    existing.metadata_revision = revision;
    configuration.apply(existing);
}

/// Client saves never mutate the daemon-owned slice of a follow-up queue:
/// `existing` entries are the truth, `incoming` copies are only
/// echoes of them. Union them back before the wholesale replace so a
/// projection written before a mirror arrived cannot erase a parked prompt.
pub(super) fn preserve_daemon_queued_messages(
    existing: &AgentSession,
    incoming: &mut AgentSession,
) {
    let queued_ids: HashSet<_> = existing
        .queued_messages
        .iter()
        .filter(|queued| queued.durable)
        .map(|queued| queued.id)
        .collect();
    if !queued_ids.is_empty() {
        // A transcript save cannot turn a provisional prompt into a send.
        if let Some(turn_id) = incoming.messages.iter().find_map(|message| {
            if queued_ids.contains(&message.id) {
                message.turn_id
            } else {
                None
            }
        }) {
            incoming.unwind_unstarted_turn(turn_id);
            incoming.status = existing.status;
        }
        incoming
            .messages
            .retain(|message| !queued_ids.contains(&message.id));
    }
    incoming
        .queued_messages
        .retain(|queued| !queued.is_agent_owned() && !queued.durable);
    incoming.queued_messages.extend(
        existing
            .queued_messages
            .iter()
            .filter(|queued| queued.is_agent_owned() || queued.durable)
            .cloned(),
    );
    incoming
        .queued_messages
        .sort_by_key(|queued| queued.created_at);
}

/// Ending checkpoints are produced and stored by the daemon. A second client
/// may still save a projection created just before capture completed; never
/// let that stale projection erase the canonical Git snapshot.
pub(super) fn preserve_daemon_checkpoints(existing: &AgentSession, incoming: &mut AgentSession) {
    for turn in &mut incoming.turns {
        let Some(checkpoint) = existing
            .turns
            .iter()
            .find(|candidate| candidate.turn_count == turn.turn_count)
            .and_then(|candidate| candidate.checkpoint.as_ref())
            .filter(|checkpoint| {
                matches!(
                    checkpoint.status,
                    CheckpointStatus::Ready | CheckpointStatus::Unavailable
                )
            })
        else {
            continue;
        };
        turn.checkpoint = Some(checkpoint.clone());
    }
}
