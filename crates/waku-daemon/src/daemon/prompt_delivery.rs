use super::*;

/// The provider-facing envelope for a task-to-task prompt: names the
/// sending task so the receiving agent knows another of the user's agents —
/// not the user — is talking, and has the id it needs to answer through
/// `goddard-agent`. The transcript keeps `prompt` verbatim; `None` means
/// send it unwrapped (unattributed sender, or a task messaging itself).
pub(super) fn agent_prompt_envelope(
    task_state: &Mutex<PersistedState>,
    target: Uuid,
    sender: Option<Uuid>,
    prompt: &str,
) -> Option<String> {
    let sender_id = sender.filter(|sender| *sender != target)?;
    let state = task_state.lock();
    let sender_session = state
        .sessions
        .iter()
        .find(|session| session.id == sender_id);
    let relation = if sender_session.is_some_and(|sender| sender.side_chat_of == Some(target)) {
        "your side chat"
    } else {
        "the agent of another Goddard task"
    };
    let title = sender_session
        .map(|session| {
            session
                .display_title()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|title| !title.is_empty());
    let origin = match title {
        Some(title) => format!("{relation} \"{title}\" (task id {sender_id})"),
        None => format!("{relation} (task id {sender_id})"),
    };
    Some(format!(
        "The message below is from {origin}, sent through `goddard-agent` on \
         the user's behalf — the user can see this exchange. To send a \
         message back, run \
         `goddard-agent prompt {sender_id} --text '<reply>'`.\n\n{prompt}"
    ))
}

/// Employee updates may wake their supervisor only after the employee's
/// open turn settles, so transcript reads include the complete report.
pub(super) fn employee_update_streaming(
    target: Uuid,
    sender: Option<Uuid>,
    agent: &crate::agent::AgentState,
    boss: &crate::boss::BossService,
) -> bool {
    sender.is_some_and(|sender| {
        agent.has_open_turn(sender)
            && boss
                .employee(sender)
                .is_some_and(|employee| boss.report_target(&employee) == Some(target))
    })
}

/// Boss notifications yield to open turns, composer-owned follow-ups, and
/// a user stop — the user halted the Boss, so parked deliveries wait for
/// the next user-initiated resume instead of reactivating it. Check the
/// durable queue: settlement can run before the client dequeues the user's
/// next prompt, and restart recovery has no in-memory user queue.
pub(super) fn boss_notification_waiting(
    target: Uuid,
    agent: &crate::agent::AgentState,
    boss: &crate::boss::BossService,
    task_state: &Mutex<PersistedState>,
) -> bool {
    boss.is_boss(target)
        && (agent.user_stopped(target)
            || agent.has_open_turn(target)
            || agent.is_working(target)
            || task_state
                .lock()
                .sessions
                .iter()
                .find(|session| session.id == target)
                .is_none_or(|session| {
                    session.active_turn_id().is_some()
                        || session.queued_messages.iter().any(|message| {
                            matches!(message.source, crate::model::QueuedMessageSource::User)
                        })
                }))
}

pub(super) fn automation_prompt_waiting(
    target: Uuid,
    message_id: Option<Uuid>,
    agent: &crate::agent::AgentState,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    automations: &AutomationService,
) -> bool {
    if !message_id.is_some_and(|id| automations.is_run_message(id)) {
        return false;
    }
    if agent.has_open_turn(target) {
        return true;
    }
    pending_persisted_turn(target, task_state, task_store)
}

/// A human prompt owns its turn before the provider emits TurnStarted.
fn pending_persisted_turn(
    target: Uuid,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
) -> bool {
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == target)
    else {
        return false;
    };
    if let Err(error) = task_store.hydrate(session) {
        eprintln!("could not check the active turn for task {target}: {error:#}");
        return true;
    }
    session.active_turn_id().is_some()
}

pub(super) fn automatic_counsel_waiting(
    session_id: Uuid,
    entry: &crate::agent::AgentPrompt,
    boss: &crate::boss::BossService,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
) -> bool {
    super::counsel::is_automatic_counsel_prompt(entry)
        && boss.is_counsel(session_id)
        && pending_persisted_turn(session_id, task_state, task_store)
}

/// Only finalized plans bypass Boss notification and sender-settlement holds.
/// Providers without steering finish cancellation before opening the handoff.
pub(super) fn agent_prompt_waiting(
    target: Uuid,
    entry: &crate::agent::AgentPrompt,
    driver: &DriverHandle,
    agent: &crate::agent::AgentState,
    boss: &crate::boss::BossService,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    automations: &AutomationService,
) -> bool {
    if agent.user_stopped(target)
        || (entry
            .sender
            .is_some_and(|sender| boss.is_boss_principal(sender))
            && boss.employee(target).is_some()
            && agent.has_open_turn(target)
            && !driver.supports_steer())
    {
        // Unsupported providers must finish cancellation before a Boss
        // correction opens another turn, including while parked for input.
        return true;
    }
    if automation_prompt_waiting(
        target,
        entry.queued_id,
        agent,
        task_state,
        task_store,
        automations,
    ) || automatic_counsel_waiting(target, entry, boss, task_state, task_store)
    {
        return true;
    }
    if entry.is_plan_finalization() {
        return agent.has_open_turn(target) && !driver.supports_steer();
    }
    boss_notification_waiting(target, agent, boss, task_state)
        || (agent.is_working(target)
            && !(employee_report_interrupts(entry) && driver.supports_steer()))
        || employee_update_streaming(target, entry.sender, agent, boss)
}

/// Urgent reports keep their interrupt delivery after waiting for the sender.
pub(super) fn employee_report_interrupts(entry: &crate::agent::AgentPrompt) -> bool {
    entry.report_trigger.as_ref().is_some_and(|trigger| {
        matches!(
            trigger.kind,
            crate::model::ReportTriggerKind::Blocker
                | crate::model::ReportTriggerKind::Interrupted
                | crate::model::ReportTriggerKind::PlanFinalized
        )
    })
}

/// Deliver one queued agent prompt to a live session. A session with an
/// open but parked turn is messaged through the provider's steer path so
/// the prompt folds into the waiting turn; anything else begins a normal
/// new turn whose `promptSubmitted` broadcast carries the sender's
/// provenance.
/// Returns false when the same input stays parked at the head of the queue.
pub(super) fn deliver_agent_prompt(
    session_id: Uuid,
    driver: &DriverHandle,
    mut entry: crate::agent::AgentPrompt,
    sink: &EventSink,
    agent: &crate::agent::AgentState,
    auto_prompts: &AutoPromptService,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    boss: &crate::boss::BossService,
    automations: &AutomationService,
    lineage: &[Uuid],
) -> anyhow::Result<bool> {
    let automatic_counsel =
        super::counsel::is_automatic_counsel_prompt(&entry) && boss.is_counsel(session_id);
    // Serialize the last check and dispatch against recommendation writes.
    // This also covers event-forwarder drains and recovered queue entries.
    let _counsel_operation = automatic_counsel.then(|| boss.operation_guard());
    if automatic_counsel && boss.document().counsel.has_outstanding_recommendation() {
        if let Some(id) = entry.queued_id
            && let Err(error) = unmirror_agent_queued_prompt(task_state, task_store, session_id, id)
        {
            agent.requeue_front(session_id, entry);
            return Err(error);
        }
        send_agent_queue_changed(task_state, sink, session_id);
        return Ok(true);
    }
    let chat_status = || {
        entry.queued_id.and_then(|id| boss.chat_prompt_status(id))
            .or_else(|| boss.chat_coordinator_status(session_id))
    };
    let _chat_dispatch = chat_status().map(|_| boss.chat_delivery_guard());
    if let Some(status) = chat_status()
        && !matches!(status, waku_protocol::boss_chat::RequestStatus::Active | waku_protocol::boss_chat::RequestStatus::Blocked)
    {
        if let Some(id) = entry.queued_id {
            unmirror_agent_queued_prompt(task_state, task_store, session_id, id)?;
        }
        return Ok(true);
    }
    boss.require_active(session_id)?;
    // An incident-fenced Boss chat holds its queued work: delivering now
    // would record a turn the fence-denied provider can never confirm.
    if boss_incident_fenced(boss, session_id) {
        agent.requeue_front(session_id, entry);
        return Ok(false);
    }
    let automation_prompt = entry
        .queued_id
        .is_some_and(|id| automations.is_run_message(id));
    if agent.user_stopped(session_id)
        || (!entry.is_plan_finalization()
            && boss_notification_waiting(session_id, agent, boss, task_state))
        || (entry.is_plan_finalization()
            && agent.has_open_turn(session_id)
            && !driver.supports_steer())
    {
        agent.requeue_front(session_id, entry);
        return Ok(false);
    }
    if !refresh_outcome_reminder(session_id, &mut entry, sink, task_state, task_store, boss)? {
        return Ok(true);
    }
    // Boss Chat records its input before the provider call. Steer echoes
    // arrive after the call and cannot serve as that durable receipt.
    if !automation_prompt
        && !automatic_counsel
        && _chat_dispatch.is_none()
        && driver.supports_steer()
        && (agent.has_parked_turn(session_id)
            || (employee_report_interrupts(&entry) && agent.has_open_turn(session_id)))
        && !agent_queued_prompt_has_attachments(task_state, task_store, session_id, entry.queued_id)?
    {
        let mut entry = entry;
        entry.transport =
            agent_prompt_envelope(task_state, session_id, entry.sender, &entry.prompt);
        // The report joins the parked turn rather than opening one — its
        // marker sits at the accepted steer boundary.
        if let Some(trigger) = &mut entry.report_trigger {
            trigger.boundary = crate::model::ReportTriggerBoundary::Steer;
        }
        let prompt = entry
            .transport
            .clone()
            .unwrap_or_else(|| entry.prompt.clone());
        if !agent.record_pending_steer(session_id, entry) {
            // A concurrent drain already steered this parked chip — its
            // echo completes the delivery and unmirrors the chip.
            return Ok(true);
        }
        driver.steer(prompt);
        return Ok(true);
    }
    let turn_id = Uuid::new_v4();
    auto_prompts.note_nonhuman_turn(session_id, turn_id);
    // A parked prompt reuses its mirrored chip's id as the delivered
    // message's id: clients folding `promptSubmitted` drop the chip and
    // adopt the transcript row in one move.
    let message_id = entry.queued_id.unwrap_or_else(Uuid::new_v4);
    if let Some(trigger) = &mut entry.report_trigger {
        trigger.boundary = crate::model::ReportTriggerBoundary::Opening;
        trigger.event_id = message_id;
    }
    let reference_context = entry
        .report_trigger
        .as_ref()
        .and_then(|trigger| trigger.reference_context.clone())
        .or_else(|| {
            let sender = entry.sender.filter(|sender| {
                boss.employee(*sender)
                    .is_some_and(|employee| boss.report_target(&employee) == Some(session_id))
            })?;
            let state = task_state.lock();
            let session = state.sessions.iter().find(|session| session.id == sender)?;
            let project = state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)?;
            Some(crate::model::ReferenceContext {
                project_root: project.path.clone(),
                worktree: session.workspace.path().map(Path::to_path_buf),
            })
        });
    let attachments = match persist_agent_prompt(
        task_state,
        task_store,
        session_id,
        &entry.prompt,
        turn_id,
        message_id,
        entry.sender,
        entry.queued_id,
        entry.hidden,
        entry.report_trigger.clone(),
        reference_context.clone(),
        boss.is_boss(session_id),
        automation_prompt || automatic_counsel || _chat_dispatch.is_some(),
        _chat_dispatch.is_some() && entry.queued_id.is_some(),
        lineage,
    )? {
        PromptPersistence::Submitted { attachments } => attachments,
        PromptPersistence::Waiting => {
            agent.requeue_front(session_id, entry);
            return Ok(false);
        }
        PromptPersistence::Duplicate => {
            send_agent_queue_changed(task_state, sink, session_id);
            return Ok(true);
        }
    };
    automations.note_prompt_delivered(session_id, message_id, turn_id)?;
    driver.trace_submission(turn_id, message_id);
    if automation_prompt || _chat_dispatch.is_some() {
        // Reserve the turn before the provider emits TurnStarted so another
        // queued delivery cannot start work in the same runtime.
        agent.note_driver_event(session_id, &DriverEvent::TurnStarted);
    }
    sink.send(event_to_wire(DriverEvent::PromptSubmitted {
        message: entry.prompt.clone(),
        turn_id,
        message_id,
        sent_by_task: entry.sender,
        hidden: entry.hidden,
        report_trigger: entry.report_trigger.clone(),
        reference_context,
    })?)?;
    send_agent_queue_changed(task_state, sink, session_id);
    let boss_chat = boss.is_boss(session_id);
    let handoff_accepted = boss_chat && boss_handoff_accepted(boss, session_id);
    let handoff = {
        let mut state = task_state.lock();
        state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .and_then(|session| {
                // The Boss's bound context package survives submission: it is
                // consumed only when provider transport acceptance records it
                // (`TurnStarted` in the event forwarder). A rejected or
                // unconfirmed send retries with the same delivery identity.
                if boss_chat {
                    if handoff_accepted {
                        None
                    } else {
                        session.pending_provider_context.clone()
                    }
                } else {
                    session.take_provider_context()
                }
            })
    };
    let prompt = agent_prompt_envelope(task_state, session_id, entry.sender, &entry.prompt)
        .unwrap_or(entry.prompt);
    let prompt = handoff.map_or(prompt.clone(), |context| {
        format!(
            "{}\n\nNext assignment: {prompt}",
            provider_context_block(&context)
        )
    });
    let prompt = wrap_boss_outbound_prompt(
        task_state,
        &automations.document(),
        boss,
        session_id,
        prompt,
    );
    if attachments.is_empty() {
        driver.prompt(prompt);
    } else {
        driver.prompt_with_attachments(prompt, attachments);
    }
    Ok(true)
}

pub(super) fn latest_provider_switch(session: &AgentSession) -> Option<(Uuid, ProviderKind)> {
    session
        .messages
        .iter()
        .rev()
        .find_map(|message| match &message.notice {
            Some(crate::model::TranscriptNotice::ProviderSwitched { to, .. }) => {
                Some((message.id, *to))
            }
            _ => None,
        })
}

/// The desktop also sends the envelope for compatibility. Keep it staged on
/// the daemon until the destination confirms its first turn.
pub(super) fn has_provider_switch_handoff(session: &AgentSession) -> bool {
    !session.boss_managed
        && latest_provider_switch(session).is_some_and(|(_, provider)| provider == session.provider)
}

/// Mark daemon-owned context so submitted-prompt mirrors can keep it out of
/// the human transcript while sending the complete text to the provider.
pub(super) fn provider_context_block(context: &str) -> String {
    format!("<goddard-provider-context>\n{context}\n</goddard-provider-context>")
}

/// A durable acceptance receipt wins over a stale task-store copy of the
/// handoff after a crash between receipt commit and context cleanup.
pub(super) fn boss_handoff_accepted(boss: &crate::boss::BossService, session_id: Uuid) -> bool {
    use waku_boss::rotation_continuity::{ContinuityDeliveryStatus, ContinuityLedger};
    ContinuityLedger::load(&boss.root().join("continuity.json")).is_ok_and(|ledger| {
        ledger.deliveries.iter().any(|delivery| {
            delivery.session_id == session_id
                && delivery.status == ContinuityDeliveryStatus::Accepted
                && delivery.attempt.as_ref().is_some_and(|attempt| {
                    ledger
                        .provider_receipts
                        .iter()
                        .any(|receipt| &receipt.attempt == attempt)
                })
        })
    })
}

/// Ownership transitions still hold intake, but provider compaction alone does
/// not revoke the active coordinator's authority.
pub(super) fn boss_incident_fenced(boss: &crate::boss::BossService, session_id: Uuid) -> bool {
    use waku_boss::{boss_rotation::RotationJournal, rotation_continuity::ContinuityLedger};
    if !boss.is_boss_principal(session_id) {
        return false;
    }
    // Intent is durable before the continuity freeze. A crash in between must
    // not let an ordinary launch or queue drain bypass replacement recovery.
    let pending_rotation = RotationJournal::load(&boss.root().join("rotation.json"))
        .map(|journal| {
            journal.intent.as_ref().is_some_and(|intent| {
                intent.old_session_id == session_id || intent.new_session_id == session_id
            })
        })
        .unwrap_or(true);
    pending_rotation
        || ContinuityLedger::load(&boss.root().join("continuity.json"))
            .map(|ledger| ledger.coordinator_frozen(session_id))
            .unwrap_or(true)
}

/// The boss-context half of an outbound boss prompt: the persona wrap
/// always applies, then every prompt to the boss carries the compact work
/// header — orientation is never gated. A full digest the router asked for
/// but could not steer replaces the header on the next prompt — whichever
/// path sends it.
pub(super) fn wrap_boss_outbound_prompt(
    task_state: &Mutex<PersistedState>,
    automations: &waku_protocol::automations::AutomationsState,
    boss: &crate::boss::BossService,
    session_id: Uuid,
    prompt: String,
) -> String {
    if session_id == waku_protocol::duo::session_id(boss.identity_and_session().0.id) {
        return format!(
            "{}\n\n{prompt}",
            provider_context_block(waku_protocol::duo::INSTRUCTIONS)
        );
    }
    let prompt = boss.prompt_with_context(session_id, prompt);
    if boss.is_counsel(session_id) {
        let state = task_state.lock();
        let (context, _) =
            waku_boss::counsel::recent_context(&state.projects, &state.sessions, session_id);
        return format!("{context}\n\n{prompt}");
    }
    if !boss.is_boss(session_id) && !boss.is_chat_coordinator(session_id) {
        return prompt;
    }
    let pins = boss.instruction_pin_context(&task_state.lock().projects);
    let prompt = if pins.is_empty() {
        prompt
    } else {
        format!("{}\n\n{prompt}", provider_context_block(&pins))
    };
    let delegation = "Own delegated work through completion. Inspect goddard-agent boss roster --all before explaining prior delegations. Correct failures autonomously within existing authority, never repeat an unchanged failing approach, and involve the human only when needed. Resolve references using the reply target and active work. Use goddard-agent boss inspect EMPLOYEE_ID for employee status and evidence. Use the UUID or Name#number from boss roster, never a bare name. The boss employee model (including --effort), access and workspace (including baseBranch) controls interrupt and resume active work. Do not repeat a blocker already posted in chat. Handle preferences, explanations of prior decisions, and routine status checks directly. Delegate substantive work by default. For project questions, bug investigations, and technical proposals, summon a read-only Assistant with goddard-agent boss assist. Specify --project for project work so the employee picks up local instructions and the human can follow the work in the sidebar. The Assistant's final answer is posted in this chat as a reply to the originating user prompt. For work that changes the project or acts outside the chat, summon an Actor with goddard-agent boss act and an outcome (--outcome-id or --new-outcome-json), or create an outcome chain. Assistants have no outcome or work item. Use the summon card as the response when all you did was delegate. When responding to an Actor blocker, send the Actor the decision using boss steer if you can resolve it yourself. The decision card is the response. Leave your final text empty in both cases; ask the human directly when their decision is needed.";
    let prompt = format!("{}\n\n{prompt}", provider_context_block(delegation));
    let pending = boss.router_take_pending(session_id);
    let work = crate::boss_context::work_context(&task_state.lock(), &boss.document(), automations);
    // The deferred verdict's full digest supersedes the header it contains.
    let block = if pending && !work.digest.is_empty() {
        work.digest
    } else {
        format!("{}{}", work.header, work.brief)
    };
    if block.is_empty() {
        return prompt;
    }
    format!("<goddard-boss-context>\n{block}\n</goddard-boss-context>\n\n{prompt}")
}

fn agent_queued_prompt_has_attachments(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    queued_id: Option<Uuid>,
) -> anyhow::Result<bool> {
    let Some(queued_id) = queued_id else { return Ok(false); };
    let mut state = task_state.lock();
    let Some(session) = state.session_mut(session_id) else { return Ok(false); };
    task_store.hydrate(session)?;
    Ok(session.queued_messages.iter().any(|queued| {
        queued.id == queued_id && !queued.attachments.is_empty()
    }))
}

pub(super) enum PromptPersistence {
    Submitted { attachments: Vec<crate::model::MessageAttachment> },
    Waiting,
    Duplicate,
}

/// Mirror an accepted agent prompt into the daemon's stored copy of the
/// task, so the message and its sender provenance persist even when no
/// client is attached to adopt it. `queued_id` names the parked chip the
/// prompt is delivering out of — it leaves the queue in the same write.
pub(super) fn persist_agent_prompt(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    message: &str,
    turn_id: Uuid,
    message_id: Uuid,
    sent_by_task: Option<Uuid>,
    queued_id: Option<Uuid>,
    hidden: bool,
    report_trigger: Option<crate::model::ReportTrigger>,
    reference_context: Option<crate::model::ReferenceContext>,
    boss_notification: bool,
    exclusive_turn: bool,
    requires_queue_claim: bool,
    lineage: &[Uuid],
) -> anyhow::Result<PromptPersistence> {
    let mut state = task_state.lock();
    let Some(index) = state
        .sessions
        .iter()
        .position(|session| session.id == session_id)
    else {
        bail!("task {session_id} is unknown to the daemon");
    };
    task_store.hydrate(&mut state.sessions[index])?;
    anyhow::ensure!(
        state.sessions[index].archived_at.is_none(),
        "task is archived"
    );
    if boss_notification || exclusive_turn {
        // Claim the durable id under the same lock as the user queue and
        // active turn. A competing settlement/scheduler delivery may have
        // rehydrated this entry before the first delivery removed its mirror.
        let session = &state.sessions[index];
        if session.active_turn_id().is_some()
            || (boss_notification
                && !report_trigger.as_ref().is_some_and(|trigger| {
                    trigger.kind == crate::model::ReportTriggerKind::PlanFinalized
                })
                && session.queued_messages.iter().any(|message| {
                    matches!(message.source, crate::model::QueuedMessageSource::User)
                }))
        {
            return Ok(PromptPersistence::Waiting);
        }
    }
    let queued = queued_id.and_then(|queued_id| {
        let queue = &mut state.sessions[index].queued_messages;
        let position = queue.iter().position(|queued| queued.id == queued_id)?;
        Some(queue.remove(position))
    });
    let dequeued = queued.is_some();
    if requires_queue_claim && !dequeued {
        return Ok(PromptPersistence::Duplicate);
    }
    let attachments = queued.map_or_else(Vec::new, |queued| queued.attachments);
    // A redriven delivery folds onto the copy that already landed — the
    // trigger's event id is the dedupe identity whether the first delivery
    // persisted by message id or a steered echo's own. For a Boss
    // notification the claim spans the whole rotation lineage: a report
    // parked on or delivered to a retired generation still counts, so a
    // refresh cannot write it a second time on the successor.
    let duplicate = lineage.iter().any(|lineage_id| {
        state
            .sessions
            .iter_mut()
            .find(|session| session.id == *lineage_id)
            .is_some_and(|held| {
                task_store.hydrate(held).is_ok()
                    && (((boss_notification || exclusive_turn)
                        && (held.messages.iter().any(|m| m.id == message_id)
                            || held.queued_messages.iter().any(|m| m.id == message_id)))
                        || report_trigger.as_ref().is_some_and(|trigger| {
                            held.messages.iter().any(|m| {
                                m.report_trigger
                                    .as_ref()
                                    .is_some_and(|held| held.event_id == trigger.event_id)
                            })
                        }))
            })
    });
    if duplicate {
        if dequeued {
            state.mark_session_dirty(session_id);
            task_store.save(&mut state)?;
        }
        return Ok(PromptPersistence::Duplicate);
    }
    let session = &mut state.sessions[index];
    session.observe_prompt_dispatch(turn_id, std::time::Instant::now());
    if session.adopt_submitted_prompt(
        message,
        turn_id,
        message_id,
        sent_by_task,
        hidden,
        report_trigger,
    ) || dequeued
    {
        if let Some(prompt) = session
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        {
            prompt.reference_context = reference_context;
            if !attachments.is_empty() {
                prompt.attachments.clone_from(&attachments);
            }
        }
        state.mark_session_dirty(session_id);
        task_store.save(&mut state)?;
    }
    Ok(PromptPersistence::Submitted { attachments })
}

/// Revalidate at the shared delivery boundary, including event-forwarder
/// drains and restart recovery. Ordinary prompts never get rewritten.
fn refresh_outcome_reminder(
    session_id: Uuid,
    entry: &mut crate::agent::AgentPrompt,
    sink: &EventSink,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    boss: &crate::boss::BossService,
) -> anyhow::Result<bool> {
    if !boss.is_boss(session_id) {
        return Ok(true);
    }
    let Some(queued_id) = entry.queued_id else {
        return Ok(true);
    };
    let references = {
        let mut state = task_state.lock();
        let Some(session) = state.session_mut(session_id) else {
            return Ok(true);
        };
        task_store.hydrate(session)?;
        let Some(queued) = session
            .queued_messages
            .iter()
            .find(|queued| queued.id == queued_id)
        else {
            return Ok(true);
        };
        if queued.outcome_reminder.is_empty() {
            // Older daemon alerts carry no trustworthy task references.
            // Discard their parked snapshots rather than revive stale claims.
            if queued.source != (crate::model::QueuedMessageSource::Agent { sent_by: None })
                || !queued
                    .content
                    .starts_with(super::summon::OUTCOME_REMINDER_HEADER)
            {
                return Ok(true);
            }
        }
        queued.outcome_reminder.clone()
    };
    if let Some(prompt) = super::summon::outcome_reminder_prompt(
        &boss.document(),
        &references,
        crate::model::unix_time(),
    ) {
        entry.prompt = prompt;
        entry.transport = None;
        return Ok(true);
    }
    unmirror_agent_queued_prompt(task_state, task_store, session_id, queued_id)?;
    send_agent_queue_changed(task_state, sink, session_id);
    Ok(false)
}

/// Park an agent prompt in the session document's follow-up queue so every
/// client renders the wait as a queued chip. The entry's id doubles as the
/// eventual transcript message id — delivery removes it.
pub(super) fn mirror_agent_queued_prompt(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    queued_id: Uuid,
    prompt: &str,
    sent_by: Option<Uuid>,
    hidden: bool,
    report_trigger: Option<crate::model::ReportTrigger>,
) -> anyhow::Result<()> {
    let mut entry = crate::model::QueuedMessage::agent(prompt, sent_by);
    entry.id = queued_id;
    entry.hidden = hidden;
    entry.report_trigger = report_trigger;
    mirror_agent_queued_message(task_state, task_store, session_id, entry)
}

pub(super) fn mirror_agent_queued_message(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    entry: crate::model::QueuedMessage,
) -> anyhow::Result<()> {
    mirror_agent_queue_with(task_state, task_store, session_id, entry, |state| {
        task_store.save(state)?;
        Ok(())
    })
}

pub(super) fn mirror_agent_queue_with(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    entry: crate::model::QueuedMessage,
    commit: impl FnOnce(&mut PersistedState) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut state = task_state.lock();
    let Some(session) = state.session_mut(session_id) else {
        bail!("task {session_id} is unknown to the daemon");
    };
    task_store.hydrate(session)?;
    anyhow::ensure!(session.archived_at.is_none(), "task is archived");
    if session
        .queued_messages
        .iter()
        .any(|queued| queued.id == entry.id)
    {
        return Ok(());
    }
    let previous_update = session.updated_at;
    session.queued_messages.push(entry);
    session.updated_at = crate::model::unix_time();
    state.mark_session_dirty(session_id);
    if let Err(error) = commit(&mut state) {
        if let Some(session) = state.session_mut(session_id) {
            session.queued_messages.pop();
            session.updated_at = previous_update;
        }
        return Err(error);
    }
    Ok(())
}

/// Drop the mirrored chip a parked-steer prompt delivered out of, once the
/// provider accepted it into the waiting turn.
pub(super) fn unmirror_agent_queued_prompt(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    queued_id: Uuid,
) -> anyhow::Result<bool> {
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return Ok(false);
    };
    task_store.hydrate(session)?;
    let before = session.queued_messages.len();
    session
        .queued_messages
        .retain(|queued| queued.id != queued_id);
    if session.queued_messages.len() == before {
        return Ok(false);
    }
    session.updated_at = crate::model::unix_time();
    state.mark_session_dirty(session_id);
    task_store.save(&mut state)?;
    Ok(true)
}

/// Refill the in-memory prompt queue from agent entries the session
/// document still mirrors as parked. The mirror survives restarts the
/// `AgentState` map does not, so a drained or never-started runtime finds
/// its backlog here instead of losing it.
pub(super) fn rehydrate_agent_queue(
    agent: &crate::agent::AgentState,
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
) {
    let seeded = {
        let mut state = task_state.lock();
        let Some(session) = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if task_store.hydrate(session).is_err() {
            return;
        }
        session
            .queued_messages
            .iter()
            .filter(|queued| !agent.queued_steer_pending(session_id, queued.id))
            .filter_map(|queued| match queued.source {
                crate::model::QueuedMessageSource::Agent { sent_by } => {
                    Some(crate::agent::AgentPrompt {
                        prompt: queued.content.clone(),
                        transport: None,
                        sender: sent_by,
                        queued_id: Some(queued.id),
                        submission_id: None,
                        context: None,
                        hidden: queued.hidden,
                        report_trigger: queued.report_trigger.clone(),
                    })
                }
                crate::model::QueuedMessageSource::User => None,
            })
            .collect::<Vec<_>>()
    };
    if !seeded.is_empty() {
        agent.seed_queue(session_id, seeded);
    }
}

/// Publish the daemon-owned follow-up queue for a session so attached
/// clients redraw the chip row. Best-effort: a dead subscriber just misses
/// the frame and picks the state up on its next hydrate.
pub(super) fn send_agent_queue_changed(
    task_state: &Mutex<PersistedState>,
    sink: &EventSink,
    session_id: Uuid,
) {
    let messages = task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .map(|session| {
            session
                .queued_messages
                .iter()
                .filter(|queued| queued.is_agent_owned())
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Ok(wire) = event_to_wire(DriverEvent::QueuedMessagesChanged { messages }) {
        let _ = sink.send(wire);
    }
}

/// Mirror a provider-accepted agent steer into the stored task the way
/// [`persist_agent_prompt`] mirrors a queued prompt. `hidden` keeps a
/// provider-facing steer out of the transcript the same way clients keep it,
/// and `report_trigger` is the employee report's wake record.
pub(super) fn record_agent_steer(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    message: &str,
    sent_by_task: Uuid,
    hidden: bool,
    report_trigger: Option<crate::model::ReportTrigger>,
    preferred_message_id: Option<Uuid>,
) {
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return;
    };
    if task_store.hydrate(session).is_err() {
        return;
    }
    // A redriven echo — a second pending steer for the same parked report,
    // or a stale one resolving after the queue delivery landed — folds
    // onto the row the first delivery wrote instead of repeating it.
    if let Some(trigger) = &report_trigger
        && session.messages.iter().any(|stored| {
            stored
                .report_trigger
                .as_ref()
                .is_some_and(|held| held.event_id == trigger.event_id)
        })
    {
        return;
    }
    // Same fold when the delivery's durable id already landed — a Counsel
    // instruction steered once and retried must not double-write.
    if preferred_message_id.is_some_and(|id| session.messages.iter().any(|stored| stored.id == id)) {
        return;
    }
    let message_id = session.push_user_message_with_presentation(
        message,
        None,
        Vec::new(),
        Vec::new(),
        Some(sent_by_task),
    );
    if let Some(stored) = session
        .messages
        .iter_mut()
        .find(|stored| stored.id == message_id)
    {
        stored.id = preferred_message_id.unwrap_or(message_id);
        stored.hidden = hidden;
        stored.report_trigger = report_trigger;
    }
    if !hidden {
        session.updated_at = crate::model::unix_time();
        session.last_reply_at = Some(session.updated_at);
    }
    state.mark_session_dirty(session_id);
    if let Err(error) = task_store.save(&mut state) {
        eprintln!(
            "goddard-daemon could not persist an agent steer for task {session_id}: {error:#}"
        );
    }
}

/// Keep the daemon's stored copy of a task's provider cursor current so
/// cold starts and thread-id resolution work without a client ever saving.
pub(super) fn record_provider_cursor(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    provider_cursor: &Option<ProviderResumeCursor>,
) {
    let Some(cursor) = provider_cursor else {
        return;
    };
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return;
    };
    if task_store.hydrate(session).is_err() || session.provider_cursor.as_ref() == Some(cursor) {
        return;
    }
    session.provider_cursor = Some(cursor.clone());
    state.mark_session_dirty(session_id);
    if let Err(error) = task_store.save(&mut state) {
        eprintln!(
            "goddard-daemon could not persist a provider cursor for task {session_id}: {error:#}"
        );
    }
}

/// Record the runtime-confirmed effective configuration so a reload
/// projects what the provider actually activated — not the last requested
/// pair. `updated_at` advances so a client save snapshotted before the
/// activation cannot supersede the confirmed fields. The activation mark
/// itself is durable: a redelivery from an older generation, or a lower
/// revision of the same one, is rejected before any field can move back.
/// Record replay progress without turning a provider fact into a user edit.
pub(super) fn record_config_activation(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    session_id: Uuid,
    activation: ConfigActivation,
) {
    let mut state = task_state.lock();
    let Some(session) = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return;
    };
    if session
        .config_activation
        .is_some_and(|current| current >= activation)
    {
        return;
    }
    if task_store.hydrate(session).is_err() {
        return;
    }
    session.config_activation = Some(activation);
    session.updated_at = crate::model::unix_time();
    state.mark_session_dirty(session_id);
    if let Err(error) = task_store.save(&mut state) {
        eprintln!(
            "goddard-daemon could not persist the activation for task {session_id}: {error:#}"
        );
    }
}
