use super::*;

#[derive(Debug)]
struct PromptHandoffUnavailable(&'static str);

impl std::fmt::Display for PromptHandoffUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PromptHandoffUnavailable {}

#[derive(Debug)]
struct QueuedPromptLaunchError(String);

impl std::fmt::Display for QueuedPromptLaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueuedPromptLaunchError {}

impl WakuBackend {
    /// Fence rewind while handing a prompt to the current driver.
    pub(super) fn reserve_driver_handoff(
        &self,
        session_id: Uuid,
        driver: &DriverHandle,
    ) -> anyhow::Result<PromptDrainReservation<'_>> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        // Callers can hold the Boss operation lock; never wait for another
        // lifecycle owner that might itself need that lock.
        let owner = lifecycle.try_lock().ok_or(PromptHandoffUnavailable(
            "task runtime is busy; retry prompt delivery",
        ))?;
        if !self
            .sessions
            .lock()
            .get(&session_id)
            .is_some_and(|entry| entry.driver.same_control(driver))
        {
            return Err(PromptHandoffUnavailable(
                "prompt delivery belongs to a stopped or replaced runtime",
            )
            .into());
        }
        let reservation = {
            let _state = self.task_state.lock();
            self.runtime_lifecycles
                .reserve_prompt_drain(session_id)
                .map_err(|_| PromptHandoffUnavailable("task is busy; retry prompt delivery"))?
        };
        drop(owner);
        Ok(reservation)
    }

    /// The session's driver when it can take a steer into an open turn —
    /// interrupt delivery and the strict steer op share this gate.
    pub(super) fn steerable_driver(&self, session_id: Uuid) -> Option<DriverHandle> {
        let driver = self
            .sessions
            .lock()
            .get(&session_id)
            .map(|entry| entry.driver.clone())?;
        (driver.supports_steer() && self.agent.has_open_turn(session_id)).then_some(driver)
    }

    /// Record and send a steer into `driver`'s open turn — callers gate
    /// on `steerable_driver` (or their own error wording) first.
    pub(super) fn send_agent_steer(
        &self,
        driver: &DriverHandle,
        session_id: Uuid,
        prompt: String,
        sender: Option<Uuid>,
    ) -> anyhow::Result<()> {
        self.send_agent_steer_with_id(driver, session_id, prompt, sender, None)
    }

    pub(super) fn send_agent_steer_with_id(
        &self,
        driver: &DriverHandle,
        session_id: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        submission_id: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let handoff = self.reserve_driver_handoff(session_id, driver)?;
        self.send_agent_steer_reserved(
            driver,
            session_id,
            prompt,
            sender,
            submission_id,
            &handoff,
        )
    }

    /// Continue a handoff already reserved by a caller performing related state changes.
    pub(super) fn send_agent_steer_reserved(
        &self,
        driver: &DriverHandle,
        session_id: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        submission_id: Option<Uuid>,
        handoff: &PromptDrainReservation<'_>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            handoff.session_id == session_id,
            "prompt handoff belongs to another task"
        );
        anyhow::ensure!(
            self.agent.has_open_turn(session_id),
            "task has no running turn to steer"
        );
        let transport = agent_prompt_envelope(&self.task_state, session_id, sender, &prompt);
        self.agent.record_pending_steer(
            session_id,
            crate::agent::AgentPrompt {
                prompt: prompt.clone(),
                transport: transport.clone(),
                sender,
                // A direct steer never parks — no chip to mirror.
                queued_id: None,
                submission_id,
                context: None,
                hidden: false,
                report_trigger: None,
            },
        );
        driver.steer(transport.unwrap_or(prompt));
        // A steer landing mid-turn is the supervisor's answer to a raised
        // blocker — the flagged presentation goes stale the moment fresh
        // direction arrives, not when the employee next expires.
        if let Err(error) = self.boss.clear_employee_blocker(session_id) {
            eprintln!("could not clear a Boss employee's blocker: {error:#}");
        }
        Ok(())
    }

    /// Boss corrections own immediate delivery; scheduler admission is handled
    /// by the caller before reaching this live-runtime boundary. Legacy parked
    /// prompts retain their identities and are never bulk-steered here.
    pub(super) fn deliver_boss_employee_prompt(
        &self,
        target: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        if self.session_quarantined(target) {
            bail!("received files are quarantined until trusted");
        }
        if self
            .boss
            .employee(target)
            .is_some_and(|employee| employee.workspace_transition)
        {
            return self.queue_agent_prompt(target, prompt, sender, events);
        }
        self.agent.clear_user_stop(target);
        if let Some(driver) = self.steerable_driver(target) {
            self.send_agent_steer(&driver, target, prompt, sender)?;
            return Ok(());
        }
        let fallback = self
            .sessions
            .lock()
            .get(&target)
            .map(|entry| entry.driver.clone())
            .filter(|driver| !driver.supports_steer() && self.agent.has_open_turn(target));
        if let Some(driver) = fallback {
            // Persist without draining: even a parked unsupported turn must
            // settle before we can open the correction. A crash leaves the
            // same durable ID for ordinary recovery, never a second assignment.
            let queued_id = Uuid::new_v4();
            mirror_agent_queued_prompt(
                &self.task_state,
                &self.task_store,
                target,
                queued_id,
                &prompt,
                sender,
                false,
                None,
            )?;
            self.agent.enqueue(
                target,
                crate::agent::AgentPrompt {
                    prompt,
                    transport: None,
                    sender,
                    queued_id: Some(queued_id),
                    submission_id: None,
                    context: None,
                    hidden: false,
                    report_trigger: None,
                },
            );
            self.agent.expect_daemon_interrupt(target);
            driver.cancel();
            self.wake_summon_queue();
        } else {
            self.queue_agent_prompt(target, prompt, sender, events)?;
        }
        Ok(())
    }

    /// `agent prompt`: deliver a message to an existing task, by Waku task
    /// id or provider-native thread id. Queue mode holds the prompt in a
    /// daemon-side per-session queue until the target is idle; steer mode
    /// injects it into the running turn; interrupt mode steers when a turn
    /// is open and queues otherwise.
    pub(super) fn agent_prompt(
        &self,
        sender: Option<Uuid>,
        task_id: Option<Uuid>,
        thread_id: Option<String>,
        provider: Option<ProviderKind>,
        prompt: String,
        delivery: AgentPromptDelivery,
        events: EventSink,
    ) -> anyhow::Result<ResponsePayload> {
        let counsel = sender.filter(|id| self.boss.is_counsel(*id));
        // Counsel relays human input under its own experiment flag plus
        // the Boss one it rides on. Unmanaged agents still need the
        // separate cross-task tools setting.
        if counsel.is_some() {
            anyhow::ensure!(
                self.counsel_enabled(),
                "Counsel is disabled by the experiment setting"
            );
        } else {
            self.require_agent_tools()?;
        }
        if prompt.trim().is_empty() {
            bail!("agent prompts require a prompt");
        }
        // Check the authenticated sender before resolving any supplied address.
        // Both steer-supervisor and legacy task/thread prompts reach this gate.
        if sender.is_some_and(|id| self.boss.employee_including_retired(id).is_some()) {
            bail!(
                "employees cannot prompt or steer the Boss or supervisor — use \
                 `goddard-agent boss report-blocker` only when supervisor or human action \
                 is required to proceed; otherwise report results at turn end"
            );
        }
        if task_id.is_none() && thread_id.is_none() {
            bail!(
                "steer-supervisor is unavailable; use `goddard-agent boss report-blocker` \
                 for actionable employee blockers or report results at turn end"
            );
        }
        let target = self.resolve_agent_target(task_id, thread_id, provider)?;
        if let Some(counsel) = counsel {
            self.require_counsel_human_turn(counsel)?;
            let state = self.task_state.lock();
            anyhow::ensure!(
                !self.boss.is_managed(target)
                    && self.boss.employee_including_retired(target).is_none()
                    && state.sessions.iter().any(|session| {
                        session.id == target
                            && !session.boss_managed
                            && !session.incognito
                            && session.planning.is_none()
                            && session.side_chat_of.is_none()
                            && session.friend_peer_id.is_none()
                            && !state.projects.iter().any(|project| {
                                project.id == session.project_id && project.is_friends()
                            })
                    }),
                "Counsel can message existing normal tasks; use the Counsel handoff command for Boss"
            );
        }
        // An address resolved against a stale Boss pointer still means "the
        // Boss" — deliver it to the committed owner exactly once.
        let target = self.boss_active_alias(target);
        // The control branch speaks employee semantics — queue admission,
        // expiry requeue — and rejects any target off the roster. A boss
        // principal addressing an unmanaged task takes the ordinary
        // task-prompt path below instead. Managed senders that are not boss
        // principals cannot get here: employees are refused above.
        if self.boss.is_managed(target)
            || sender.is_some_and(|id| {
                counsel.is_none() && self.boss.is_managed(id) && !self.boss.is_boss_principal(id)
            })
        {
            use waku_protocol::boss::EmployeeLifecycle;
            self.boss.require_control(sender, target)?;
            // Queue delivery to a queued ticket joins its dispatch
            // envelope; a prompt to a finished employee re-enters
            // admission and resumes the same transcript once dispatched.
            match self.boss.employee_lifecycle(target) {
                Some(EmployeeLifecycle::Queued) => {
                    if !self.boss.append_queued_prompt(target, prompt.clone())? {
                        bail!("employee {target} is no longer queued");
                    }
                    return Ok(ResponsePayload::Ack);
                }
                Some(EmployeeLifecycle::Dispatching) => {
                    // Mid-launch — the parked queue drains once the
                    // runtime lands.
                    self.queue_agent_prompt(target, prompt, sender, &events)?;
                    return Ok(ResponsePayload::Ack);
                }
                Some(EmployeeLifecycle::Finishing) => {
                    bail!("employee {target} is finishing; try again in a moment")
                }
                _ => {}
            }
            let was_expired = self
                .boss
                .employee(target)
                .is_some_and(|employee| employee.expired())
                || self
                    .boss
                    .document()
                    .retired_employees
                    .iter()
                    .any(|employee| employee.session_id == target);
            if was_expired {
                self.requeue_employee(target, sender, |ticket, started| {
                    if started {
                        ticket.prompt.clear();
                        ticket.pending_prompts.push(prompt.clone());
                    } else {
                        ticket.prompt = prompt.clone();
                        ticket.pending_prompts.clear();
                    }
                })?;
                return Ok(ResponsePayload::Ack);
            }
            self.boss.require_active(target)?;
        }
        if self.session_quarantined(target) {
            bail!("received files are quarantined until trusted");
        }
        if sender.is_some_and(|id| self.boss.is_boss_principal(id))
            && self.boss.employee(target).is_some()
            && !matches!(delivery, AgentPromptDelivery::Steer)
        {
            self.deliver_boss_employee_prompt(target, prompt, sender, &events)?;
            return Ok(ResponsePayload::Ack);
        }
        if employee_update_streaming(target, sender, &self.agent, &self.boss) {
            self.queue_agent_prompt(target, prompt, sender, &events)?;
            return Ok(ResponsePayload::Ack);
        }
        match delivery {
            AgentPromptDelivery::Interrupt => {
                match self.steerable_driver(target) {
                    Some(driver) => self.send_agent_steer(&driver, target, prompt, sender)?,
                    None => self.queue_agent_prompt(target, prompt, sender, &events)?,
                }
                Ok(ResponsePayload::Ack)
            }
            AgentPromptDelivery::Steer => {
                let driver = self
                    .sessions
                    .lock()
                    .get(&target)
                    .map(|entry| entry.driver.clone())
                    .ok_or_else(|| anyhow!("task {target} has no running session to steer"))?;
                if !self.agent.has_open_turn(target) {
                    bail!("task {target} has no running turn to steer");
                }
                if !driver.supports_steer() {
                    bail!("the task's provider does not support steering");
                }
                self.send_agent_steer(&driver, target, prompt, sender)?;
                Ok(ResponsePayload::Ack)
            }
            AgentPromptDelivery::Queue => {
                self.queue_agent_prompt(target, prompt, sender, &events)?;
                Ok(ResponsePayload::Ack)
            }
        }
    }

    /// Queue-mode delivery shared with the automation scheduler: the prompt
    /// waits behind any open turn and drains once the session goes idle.
    /// Enqueueing before the working check means a prompt can never slip
    /// between a finishing turn and its queue drain.
    pub(crate) fn queue_agent_prompt(
        &self,
        target: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        self.queue_agent_prompt_with_id(target, prompt, sender, false, None, None, events)
    }

    pub(super) fn queue_agent_prompt_hidden(
        &self,
        target: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        self.queue_agent_prompt_with_id(target, prompt, sender, true, None, None, events)
    }

    /// A deterministic `queued_id` rides durable deliveries — dispatch
    /// notifications — so redelivery dedupes on it through both the parked
    /// mirror and the delivered message row.
    pub(crate) fn queue_agent_prompt_with_id(
        &self,
        target: Uuid,
        prompt: String,
        sender: Option<Uuid>,
        hidden: bool,
        queued_id: Option<Uuid>,
        report_trigger: Option<crate::model::ReportTrigger>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        let mut message = crate::model::QueuedMessage::agent(prompt, sender);
        message.id = queued_id.unwrap_or_else(Uuid::new_v4);
        message.hidden = hidden;
        message.report_trigger = report_trigger;
        match self.queue_agent_message(target, message, events) {
            Err(error) if error.is::<QueuedPromptLaunchError>() => {
                eprintln!("queued agent prompt is waiting for runtime startup: {error:#}");
                Ok(())
            }
            result => result,
        }
    }

    /// Queue a durable daemon message, including any delivery-time references.
    pub(super) fn queue_agent_message(
        &self,
        target: Uuid,
        mut message: crate::model::QueuedMessage,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        let _admission = self.idle_shutdown.enter()?;
        let crate::model::QueuedMessageSource::Agent { sent_by: sender } = message.source else {
            anyhow::bail!("daemon prompt must be agent-owned");
        };
        let prompt = message.content.clone();
        let hidden = message.hidden;
        let queued_id = message.id;
        // Rotation preserves the message and its task references together.
        let target = self.boss_active_alias(target);
        let plan_finalized = message
            .report_trigger
            .as_ref()
            .is_some_and(|trigger| trigger.kind == crate::model::ReportTriggerKind::PlanFinalized);
        if let Some(trigger) = &mut message.report_trigger {
            trigger.event_id = queued_id;
        }
        let report_trigger = message.report_trigger.clone();
        self.agent.enqueue(
            target,
            crate::agent::AgentPrompt {
                prompt: prompt.clone(),
                // Wrapped at delivery so a renamed sender and a late
                // relationship read their current values.
                transport: None,
                sender,
                queued_id: Some(queued_id),
                submission_id: None,
                context: None,
                hidden,
                report_trigger: report_trigger.clone(),
            },
        );
        let managed = self.boss.is_managed(target);
        if managed {
            // Result indexes must survive a failed supervisor launch and a
            // subsequent daemon restart, even when the supervisor was idle.
            mirror_agent_queued_message(
                &self.task_state,
                &self.task_store,
                target,
                message.clone(),
            )?;
        }
        // A queued or dispatching ticket owns no settled runtime — park
        // the prompt in the mirrored queue; dispatch drains it when the
        // launch lands.
        // A workspace move likewise must not launch or deliver into the
        // old directory; its continuation drains these prompts after the move.
        if self
            .boss
            .employee(target)
            .is_some_and(|employee| employee.workspace_transition)
        {
            return Ok(());
        }
        if self.boss.employee_lifecycle(target).is_some_and(|state| {
            matches!(
                state,
                waku_protocol::boss::EmployeeLifecycle::Queued
                    | waku_protocol::boss::EmployeeLifecycle::Dispatching
            )
        }) {
            return Ok(());
        }
        if self.boss_incident_fenced(target) {
            return Ok(());
        }
        if plan_finalized {
            let (runtime_id, driver) =
                self.ensure_queued_agent_runtime(target, events, &message, managed)?;
            let _handoff = match self.reserve_driver_handoff(target, &driver) {
                Ok(handoff) => handoff,
                Err(error) if error.is::<PromptHandoffUnavailable>() => {
                    return self.defer_accepted_agent_message(
                        target,
                        &events.for_session(target, runtime_id),
                        &message,
                        managed,
                    );
                }
                Err(error) => return Err(error),
            };
            if self.agent.has_open_turn(target) && !driver.supports_steer() {
                self.agent.expect_daemon_interrupt(target);
                driver.cancel();
            }
            return self.drain_accepted_agent_message(
                target,
                &driver,
                &events.for_session(target, runtime_id),
                &message,
                managed,
            );
        }
        if boss_notification_waiting(target, &self.agent, &self.boss, &self.task_state)
            || self.boss_incident_fenced(target)
            || self.agent.user_stopped(target)
            || self.agent.is_working(target)
            || automation_prompt_waiting(
                target,
                Some(queued_id),
                &self.agent,
                &self.task_state,
                &self.task_store,
                &self.automations,
            )
            || employee_update_streaming(target, sender, &self.agent, &self.boss)
        {
            // The runtime event forwarder delivers queued prompts in
            // order once the provider finishes the turn. Mirror the wait
            // into the session document so every client renders the parked
            // prompt as a queued follow-up chip.
            if !managed {
                mirror_agent_queued_message(
                    &self.task_state,
                    &self.task_store,
                    target,
                    message.clone(),
                )?;
            }
            if let Some(runtime_id) = self.runtime_id_for(target) {
                send_agent_queue_changed(
                    &self.task_state,
                    &events.for_session(target, runtime_id),
                    target,
                );
            }
            // Wake even if the sender settled after the hold check.
            self.wake_summon_queue();
            return Ok(());
        }
        let (runtime_id, driver) =
            self.ensure_queued_agent_runtime(target, events, &message, managed)?;
        let sink = events.for_session(target, runtime_id);
        self.drain_accepted_agent_message(target, &driver, &sink, &message, managed)
    }

    fn ensure_queued_agent_runtime(
        &self,
        target: Uuid,
        events: &EventSink,
        message: &crate::model::QueuedMessage,
        managed: bool,
    ) -> anyhow::Result<(Uuid, DriverHandle)> {
        match self.ensure_agent_runtime(target, events) {
            Ok(runtime) => Ok(runtime),
            Err(error) => {
                // Managed tasks were mirrored before launch; ordinary tasks
                // need the same recovery if their launch fails.
                if !managed {
                    mirror_agent_queued_message(
                        &self.task_state,
                        &self.task_store,
                        target,
                        message.clone(),
                    )?;
                }
                self.wake_summon_queue();
                Err(QueuedPromptLaunchError(format!("{error:#}")).into())
            }
        }
    }

    /// A failed admission has not consumed the prompt. Keep its durable
    /// identity and let the scheduler retry rather than invite a duplicate.
    fn drain_accepted_agent_message(
        &self,
        target: Uuid,
        driver: &DriverHandle,
        sink: &EventSink,
        message: &crate::model::QueuedMessage,
        managed: bool,
    ) -> anyhow::Result<()> {
        match self.drain_agent_queue(target, driver, sink) {
            Err(error) if error.is::<PromptHandoffUnavailable>() => {
                self.defer_accepted_agent_message(target, sink, message, managed)
            }
            result => result,
        }
    }

    fn defer_accepted_agent_message(
        &self,
        target: Uuid,
        sink: &EventSink,
        message: &crate::model::QueuedMessage,
        managed: bool,
    ) -> anyhow::Result<()> {
        if !managed {
            mirror_agent_queued_message(
                &self.task_state,
                &self.task_store,
                target,
                message.clone(),
            )?;
        }
        send_agent_queue_changed(&self.task_state, sink, target);
        self.wake_summon_queue();
        Ok(())
    }

    pub(crate) fn auto_prompt_settings(&self) -> crate::DaemonSettings {
        self.settings.get()
    }

    /// The configured eval backend with its credential hydrated — `None`
    /// when the pick cannot serve evaluations or still lacks a field, so
    /// eval-backed work degrades instead of spending a doomed call.
    pub(crate) fn resolved_eval(&self) -> Option<waku_protocol::eval::EvalSettings> {
        crate::inference::resolve_eval(&self.settings.get(), &self.inference_secrets)
    }

    pub(crate) fn auto_prompt_turn_is_latest(&self, session_id: Uuid, turn_id: Uuid) -> bool {
        if self.agent.is_working(session_id) {
            return false;
        }
        self.task_state.lock().sessions.iter().any(|session| {
            session.id == session_id
                && session.archived_at.is_none()
                && session.turns.last().is_some_and(|turn| turn.id == turn_id)
                && session.queued_messages.is_empty()
        })
    }

    pub(crate) fn queue_auto_prompt(
        &self,
        session_id: Uuid,
        source_turn: Uuid,
        prompt: String,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        if !self.auto_prompt_turn_is_latest(session_id, source_turn) {
            bail!("task moved on before auto prompt dispatch");
        }
        if self.session_quarantined(session_id) {
            bail!("task is quarantined");
        }
        if !self.sessions.lock().contains_key(&session_id) {
            bail!("task runtime is unavailable");
        }
        self.queue_agent_prompt(session_id, prompt, None, events)
    }

    /// Pop every queued agent prompt for the session, in submission order.
    /// A turn that started working mid-drain holds the remainder for the
    /// provider's finish event.
    pub(super) fn drain_agent_queue(
        &self,
        session_id: Uuid,
        driver: &DriverHandle,
        sink: &EventSink,
    ) -> anyhow::Result<()> {
        let _reservation = self.reserve_driver_handoff(session_id, driver)?;
        rehydrate_agent_queue(&self.agent, &self.task_state, &self.task_store, session_id);
        // An incident-fenced Boss chat holds its queue: popping and
        // "delivering" into a fence-denied provider boundary would record
        // the message while silently dropping the effect.
        if self.boss_incident_fenced(session_id) {
            return Ok(());
        }
        while let Some(entry) = self.agent.pop_queued(session_id) {
            if agent_prompt_waiting(
                session_id,
                &entry,
                driver,
                &self.agent,
                &self.boss,
                &self.task_state,
                &self.task_store,
                &self.automations,
            ) {
                self.agent.requeue_front(session_id, entry);
                break;
            }
            deliver_agent_prompt(
                session_id,
                driver,
                entry,
                sink,
                &self.agent,
                &self.auto_prompts,
                &self.task_state,
                &self.task_store,
                &self.boss,
                &self.automations,
                &self.boss_lineage_sessions(session_id),
            )?;
        }
        Ok(())
    }

    /// The running runtime's id for a session, when one is live. Queue
    /// change events go out on that runtime's stream so attached clients
    /// redraw the chip row without waiting for the next save cycle.
    pub(super) fn runtime_id_for(&self, session_id: Uuid) -> Option<Uuid> {
        self.sessions
            .lock()
            .get(&session_id)
            .map(|entry| entry.runtime_id)
    }

    /// Cancel a parked agent prompt — the chip's own remove affordance.
    /// Works whether or not the session's runtime is up: the in-memory
    /// queue and the session document's mirrored entry are both cleared.
    pub(super) fn cancel_queued_prompt(
        &self,
        session_id: Uuid,
        queued_message_id: Uuid,
        events: &EventSink,
    ) -> anyhow::Result<ResponsePayload> {
        self.agent.remove_queued(session_id, queued_message_id);
        {
            let mut state = self.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("task {session_id} is unknown to the daemon"))?;
            self.task_store.hydrate(session)?;
            let index = session
                .queued_messages
                .iter()
                .position(|queued| queued.id == queued_message_id);
            if let Some(index) = index {
                if !session.queued_messages[index].is_agent_owned() {
                    bail!(
                        "queued message {queued_message_id} is owned by the client, not the daemon"
                    );
                }
                session.queued_messages.remove(index);
                session.updated_at = crate::model::unix_time();
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
            // The chip may already have been cleared when delivery began;
            // clients can still send its in-flight remove request afterward.
        }
        if let Some(runtime_id) = self.runtime_id_for(session_id) {
            send_agent_queue_changed(
                &self.task_state,
                &events.for_session(session_id, runtime_id),
                session_id,
            );
        }
        Ok(ResponsePayload::Ack)
    }
}
