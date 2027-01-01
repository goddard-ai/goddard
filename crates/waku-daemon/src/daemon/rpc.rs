use super::*;
use waku_base::request_timing::phase;

impl WakuBackend {
    fn stop_lost_turn(
        &self,
        session_id: Uuid,
        turn_id: Uuid,
        history_generation: u64,
        metadata_revision: u64,
    ) -> anyhow::Result<ResponsePayload> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        anyhow::ensure!(
            !self.sessions.lock().contains_key(&session_id),
            "the task has a runtime"
        );
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .starting_tasks
                .lock()
                .contains(&session_id),
            "the task runtime is starting"
        );
        let mut state = self.task_state.lock();
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .rewinding
                .lock()
                .contains(&session_id)
                && !self
                    .runtime_lifecycles
                    .prompt_drains
                    .lock()
                    .contains_key(&session_id),
            "the task is changing"
        );
        let session = state
            .session_mut(session_id)
            .ok_or_else(|| anyhow!("task {session_id} is unavailable"))?;
        self.task_store.hydrate(session)?;
        anyhow::ensure!(
            session.archived_at.is_none()
                && session.history_generation == history_generation
                && session.metadata_revision == metadata_revision
                && session.turns.last().is_some_and(|turn| {
                    turn.id == turn_id
                        && ((turn.status == crate::model::TurnStatus::Running
                            && session.status.is_busy())
                            || (turn.status == crate::model::TurnStatus::Interrupted
                                && !session.status.is_busy()
                                && matches!(
                                    turn.interruption,
                                    Some(
                                        crate::model::TurnInterruption::Daemon
                                            | crate::model::TurnInterruption::You
                                    )
                                )))
                }),
            "the task changed before Stop"
        );
        let previous = session.clone();
        if session
            .interrupt_active_turn(crate::model::TurnInterruption::You)
            .is_none()
        {
            if let Some(turn) = session.turns.last_mut() {
                turn.interruption = Some(crate::model::TurnInterruption::You);
            }
        }
        session.status = crate::model::SessionStatus::Idle;
        for message in &mut session.messages {
            message.streaming = false;
        }
        for block in &mut session.transcript_blocks {
            for activity in &mut block.activities {
                activity.complete = true;
            }
        }
        session.updated_at = crate::model::unix_time();
        let stopped = session.clone();
        state.mark_session_dirty(session_id);
        if let Err(error) = self.task_store.save(&mut state) {
            if let Some(session) = state.session_mut(session_id) {
                *session = previous;
            }
            return Err(error.into());
        }
        drop(state);
        self.agent.note_user_stop(session_id);
        Ok(ResponsePayload::Session {
            session: Some(stopped),
        })
    }

    fn settle_lost_turn(
        &self,
        session_id: Uuid,
        turn_id: Uuid,
        history_generation: u64,
        metadata_revision: u64,
        resume_planned: bool,
    ) -> anyhow::Result<ResponsePayload> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        anyhow::ensure!(
            !self.sessions.lock().contains_key(&session_id),
            "the task has a runtime"
        );
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .starting_tasks
                .lock()
                .contains(&session_id),
            "the task runtime is starting"
        );
        let mut state = self.task_state.lock();
        anyhow::ensure!(
            !self.runtime_lifecycles.rewinding.lock().contains(&session_id)
                && !self
                    .runtime_lifecycles
                    .prompt_drains
                    .lock()
                    .contains_key(&session_id),
            "the task is changing"
        );
        let session = state
            .session_mut(session_id)
            .ok_or_else(|| anyhow!("task {session_id} is unavailable"))?;
        self.task_store.hydrate(session)?;
        anyhow::ensure!(
            session.archived_at.is_none()
                && session.history_generation == history_generation
                && session.metadata_revision == metadata_revision
                && session.status.is_busy()
                && session.turns.last().is_some_and(|turn| {
                    turn.id == turn_id && turn.status == crate::model::TurnStatus::Running
                }),
            "the task changed before recovery"
        );
        let previous = session.clone();
        let may_resume = resume_planned
            && session.provider_cursor.is_some()
            && session
                .turns
                .last()
                .is_some_and(|turn| turn.provider_turn_started);
        session.interrupt_active_turn(crate::model::TurnInterruption::Daemon);
        session.status = crate::model::SessionStatus::Idle;
        if may_resume {
            session.push_message(
                crate::model::MessageRole::System,
                crate::tr!("session.daemon_restarted_resuming"),
            );
        }
        for message in &mut session.messages {
            message.streaming = false;
        }
        for block in &mut session.transcript_blocks {
            block.activities.retain(|activity| {
                activity
                    .reasoning
                    .as_ref()
                    .is_none_or(|reasoning| !reasoning.content.trim().is_empty())
            });
            for activity in &mut block.activities {
                activity.complete = true;
            }
        }
        session
            .transcript_blocks
            .retain(|block| !block.activities.is_empty());
        session.updated_at = crate::model::unix_time();
        let settled = session.clone();
        state.mark_session_dirty(session_id);
        if let Err(error) = self.task_store.save(&mut state) {
            if let Some(session) = state.session_mut(session_id) {
                *session = previous;
            }
            return Err(error.into());
        }
        Ok(ResponsePayload::Session {
            session: Some(settled),
        })
    }

    fn set_desktop_queued_prompt(
        &self,
        session_id: Uuid,
        id: Uuid,
        message: Option<crate::model::QueuedMessage>,
    ) -> anyhow::Result<ResponsePayload> {
        anyhow::ensure!(!id.is_nil(), "queued prompt requires an id");
        let mut state = self.task_state.lock();
        let session = state
            .session_mut(session_id)
            .ok_or_else(|| anyhow!("task {session_id} is unknown to the daemon"))?;
        self.task_store.hydrate(session)?;
        anyhow::ensure!(
            !session.incognito && !session.boss_managed && session.has_started(),
            "task does not support durable desktop follow-ups"
        );
        let previous = session.queued_messages.clone();
        if let Some(mut message) = message {
            anyhow::ensure!(
                session.archived_at.is_none()
                    && message.id == id
                    && !message.hidden
                    && !message.is_agent_owned()
                    && !message.content.trim().is_empty(),
                "invalid desktop follow-up"
            );
            if session.messages.iter().any(|stored| stored.id == id) {
                return Ok(ResponsePayload::Ack);
            }
            message.durable = true;
            if let Some(existing) = session
                .queued_messages
                .iter_mut()
                .find(|queued| queued.id == id)
            {
                anyhow::ensure!(
                    !existing.is_agent_owned(),
                    "queued prompt id is already in use"
                );
                if existing.durable {
                    anyhow::ensure!(*existing == message, "queued prompt id was reused");
                    return Ok(ResponsePayload::Ack);
                }
                *existing = message;
            } else {
                session.queued_messages.push(message);
            }
        } else {
            session
                .queued_messages
                .retain(|queued| queued.id != id || !queued.durable);
            if session.queued_messages.len() == previous.len() {
                anyhow::ensure!(
                    !session.messages.iter().any(|stored| stored.id == id),
                    "the queued prompt has already been sent"
                );
                return Ok(ResponsePayload::Ack);
            }
        }
        state.mark_session_dirty(session_id);
        if let Err(error) = self.task_store.save(&mut state) {
            if let Some(session) = state.session_mut(session_id) {
                session.queued_messages = previous;
            }
            return Err(error.into());
        }
        Ok(ResponsePayload::Ack)
    }

    fn persist_user_steer_submission(
        &self,
        session_id: Uuid,
        prompt: &str,
        queued_message: Option<crate::model::QueuedMessage>,
        require_boss: bool,
    ) -> anyhow::Result<(Uuid, bool)> {
        let queued = queued_message.unwrap_or_else(|| crate::model::QueuedMessage::new(prompt));
        anyhow::ensure!(
            matches!(queued.source, crate::model::QueuedMessageSource::User)
                && !queued.hidden
                && !queued.id.is_nil()
                && queued.content == prompt,
            "a steer must carry a visible user submission"
        );

        let mut state = self.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .ok_or_else(|| anyhow!("task {session_id} is unknown to the daemon"))?;
        self.task_store.hydrate(session)?;
        anyhow::ensure!(
            !require_boss || (session.boss_managed && session.planning.is_none()),
            "steer submission target is not a Boss chat"
        );
        anyhow::ensure!(
            session.archived_at.is_none(),
            "task is archived; reopen it before steering"
        );

        let queued_entry = session
            .queued_messages
            .iter()
            .find(|entry| entry.id == queued.id);
        if let Some(existing) = session.messages.iter().find(|message| message.id == queued.id) {
            anyhow::ensure!(
                existing.role == crate::model::MessageRole::User
                    && (queued.durable || existing.content == queued.content),
                "steer submission id was reused with different content"
            );
            // Desktop can save a preview before its deferred steer reaches
            // the daemon. Only an accepted message settles that queue entry.
            if existing.turn_id.is_some() || queued_entry.is_none() {
                return Ok((queued.id, false));
            }
        }
        if let Some(existing) = queued_entry {
            anyhow::ensure!(
                (existing.durable && queued.durable)
                    || (existing.content == queued.content
                        && existing.display_content == queued.display_content
                        && existing.attachments == queued.attachments
                        && existing.atoms == queued.atoms),
                "steer submission id was reused with different content"
            );
            return Ok((queued.id, true));
        }

        anyhow::ensure!(!queued.durable, "the saved follow-up no longer exists");
        session.queued_messages.push(queued.clone());
        session
            .queued_messages
            .sort_by_key(|message| message.created_at);
        session.updated_at = crate::model::unix_time();
        state.mark_session_dirty(session_id);
        self.task_store.save(&mut state)?;
        Ok((queued.id, true))
    }
}

impl WakuBackend {
    fn idle_shutdown_quiescent(&self) -> bool {
        !self
            .archive_detail_prune_running
            .load(std::sync::atomic::Ordering::Acquire)
            && !self
                .scratch_sweep_running
                .load(std::sync::atomic::Ordering::Acquire)
            && self.repo_maps.0.lock().building.is_empty()
            && self.sessions.lock().is_empty()
            && self.terminals.lock().is_empty()
            && !self.task_state.lock().sessions.iter().any(|session| {
                session.status.is_busy()
                    || session.active_turn_id().is_some()
                    || !session.queued_messages.is_empty()
                    || self.agent.has_open_turn(session.id)
                    || self.agent.has_queued(session.id)
            })
            && !self.boss.document().employees.iter().any(|employee| {
                matches!(
                    employee.lifecycle(),
                    waku_protocol::boss::EmployeeLifecycle::Dispatching
                        | waku_protocol::boss::EmployeeLifecycle::Working
                        | waku_protocol::boss::EmployeeLifecycle::Finishing
                )
            })
            && !self
                .automations
                .document()
                .runs
                .iter()
                .any(|run| !run.status.is_terminal())
    }
}

impl Backend for WakuBackend {
    fn reserve_runtime_start(&self, session_id: Uuid) -> anyhow::Result<Box<dyn Send>> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        let _state = self.task_state.lock();
        anyhow::ensure!(
            !self.runtime_lifecycles.prompt_drains.lock().contains_key(&session_id),
            "a prompt is being delivered; retry starting the task"
        );
        anyhow::ensure!(
            !self.runtime_lifecycles.rewinding.lock().contains(&session_id),
            "task is rewinding; retry starting the task"
        );
        anyhow::ensure!(
            self.runtime_lifecycles
                .starting_tasks
                .lock()
                .insert(session_id),
            "task runtime is already starting"
        );
        Ok(Box::new(RuntimeStartReservation {
            lifecycles: self.runtime_lifecycles.clone(),
            session_id,
        }))
    }

    fn reserve_runtime_start_if_absent(&self, session_id: Uuid) -> anyhow::Result<Box<dyn Send>> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        anyhow::ensure!(
            !self.agent.user_stopped(session_id),
            "the task was stopped by the user"
        );
        anyhow::ensure!(
            !self.sessions.lock().contains_key(&session_id),
            "task already has a runtime"
        );
        let _state = self.task_state.lock();
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .prompt_drains
                .lock()
                .contains_key(&session_id),
            "a prompt is being delivered; retry starting the task"
        );
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .rewinding
                .lock()
                .contains(&session_id),
            "task is rewinding; retry starting the task"
        );
        anyhow::ensure!(
            self.runtime_lifecycles
                .starting_tasks
                .lock()
                .insert(session_id),
            "task runtime is already starting"
        );
        Ok(Box::new(RuntimeStartReservation {
            lifecycles: self.runtime_lifecycles.clone(),
            session_id,
        }))
    }
    fn prepare_checkpoint(
        self: Arc<Self>,
        request: &Request,
    ) -> Option<anyhow::Result<crate::server::CheckpointWait>> {
        use super::lifecycle::CheckpointKind;

        let (cwd, session_id, turn_count, kind) = match &request.command {
            Command::Workspace {
                operation:
                    WorkspaceOperation::CaptureTurnStart {
                        cwd,
                        session_id,
                        turn_count,
                        history_generation,
                    },
            } => (
                cwd,
                session_id,
                turn_count,
                CheckpointKind::Start(*history_generation),
            ),
            Command::Workspace {
                operation:
                    WorkspaceOperation::CaptureTurn {
                        cwd,
                        session_id,
                        turn_count,
                        untouched,
                        identity,
                    },
            } => (
                cwd,
                session_id,
                turn_count,
                CheckpointKind::End {
                    untouched: *untouched,
                    identity: *identity,
                },
            ),
            _ => return None,
        };
        Some(self.prepare_turn_checkpoint(cwd, *session_id, *turn_count, kind))
    }

    fn prepare_idle_shutdown(&self, owner: Uuid, request: Uuid) -> Option<Uuid> {
        self.idle_shutdown
            .prepare(owner, request, || self.idle_shutdown_quiescent())
    }

    fn commit_idle_shutdown(&self, owner: Uuid, fence: Uuid, signal: &dyn Fn()) -> bool {
        self.idle_shutdown
            .commit(owner, fence, || self.idle_shutdown_quiescent(), signal)
    }

    fn release_idle_shutdown(&self, owner: Uuid, fence: Uuid) {
        self.idle_shutdown.release(owner, fence);
    }

    fn disconnect_idle_shutdown(&self, owner: Uuid) {
        self.idle_shutdown.disconnect(owner);
    }

    fn authenticate_agent(&self, token: &str) -> Option<Uuid> {
        self.agent.resolve(token)
    }

    fn authenticate_paired(&self, token: &str) -> bool {
        self.pairing.authenticate(token)
    }

    fn request_pair(&self, device_name: &str, transport: &str) -> crate::pairing::PairReply {
        self.pairing.request_blocking(device_name, transport)
    }

    fn set_pairing_sink(&self, sink: crate::pairing::PairingSink) {
        self.pairing.set_sink(sink);
    }

    fn daemon_name(&self) -> String {
        self.our_name.clone()
    }

    fn lan_advertisement(&self) -> Option<(String, String)> {
        // The EndpointId doubles as the daemon's LAN identity — the same
        // string friend codes and iroh discovery carry.
        let id = waku_share::identity::load_or_create(&self.share_dir())
            .map(|secret| secret.public().to_string())
            .ok()?;
        Some((self.our_name.clone(), id))
    }

    fn note_exposed_port(&self, port: Option<u16>) {
        *self.exposed_port.lock() = port;
    }

    fn kickstart_reachability(&self) {
        self.share.kickstart();
    }

    fn set_friends_sink(&self, sink: crate::share::FriendsSink) {
        self.share.set_sink(sink);
    }

    fn set_task_state_sink(&self, sink: crate::share::TaskNotifier) {
        *self.task_notifier.lock() = Some(sink.clone());
        self.share.set_task_notifier(sink.clone());
        self.boss.set_task_notifier(sink.clone());
        self.automations.set_task_notifier(sink);
    }

    fn set_automations_sink(&self, sink: crate::automations::AutomationsSink) {
        self.automations.set_sink(sink);
    }

    fn set_event_source(&self, events: EventSink) {
        *self.event_source.lock() = events.clone();
        self.boss.recover_interrupted();
        self.automations.set_event_source(events.clone());
        self.auto_prompts.set_event_source(events.clone());
        // The reaper starts with the event hub: retiring a runtime needs a
        // sink, and before serve() installs one there is nothing to retire.
        if self
            .idle_reaper_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        // The stats sampler shares the guard: it owns a file and a thread,
        // so a second event-source install must not duplicate it either.
        // The probe locks each map in turn rather than nesting — per-minute
        // cadence means a consistent-as-of snapshot per map is enough.
        self.start_memory_guard();
        let probe_sessions = self.sessions.clone();
        let probe_terminals = self.terminals.clone();
        let probe_state = self.task_state.clone();
        self.stats.spawn_sampler(move || {
            let (runtimes, runtime_dirs, running) = {
                let sessions = probe_sessions.try_lock()?;
                let running: HashSet<Uuid> = sessions.keys().copied().collect();
                let dirs = sessions
                    .iter()
                    .map(|(id, entry)| (*id, entry.provider, entry.cwd.clone()))
                    .collect::<Vec<_>>();
                (sessions.len() as u32, dirs, running)
            };
            let (terminals, terminal_roots) = {
                let terminals = probe_terminals.try_lock()?;
                let roots = terminals
                    .iter()
                    .map(|(_, entry)| (entry.terminal.child_pid(), entry.owner))
                    .collect();
                (terminals.len() as u32, roots)
            };
            let (sessions_total, sessions) = {
                let state = probe_state.try_lock()?;
                (
                    state.sessions.len() as u32,
                    state
                        .sessions
                        .iter()
                        .filter_map(|session| {
                            session_stats_sample(session, running.contains(&session.id))
                        })
                        .collect(),
                )
            };
            Some(crate::stats::StatsProbe {
                runtimes,
                terminals,
                runtime_dirs: runtime_dirs
                    .into_iter()
                    .map(|(session_id, provider, cwd)| crate::stats::RuntimeDir {
                        session_id,
                        provider,
                        cwd: std::fs::canonicalize(&cwd).unwrap_or(cwd),
                    })
                    .collect(),
                terminal_roots,
                sessions_total,
                sessions,
            })
        });
        let sessions = self.sessions.clone();
        let lifecycles = self.runtime_lifecycles.clone();
        let task_state = self.task_state.clone();
        let settings = self.settings.clone();
        let agent = self.agent.clone();
        let boss = self.boss.clone();
        let repo_maps = self.repo_maps.clone();
        // A platform memory-pressure signal, when this OS has one, lets the
        // reaper shed safely evictable runtimes ahead of the age cutoff —
        // before contention becomes a daemon restart. `None` on platforms
        // without a signal or when setup failed keeps the ordinary cadence.
        // On macOS/Linux the memory guard owns pressure shedding so it can
        // reclaim one tree and resample before interrupting more work.
        let pressure = if cfg!(any(target_os = "macos", target_os = "linux")) {
            None
        } else {
            crate::pressure::watch()
        };
        let backend = self.weak_self();
        let _ = std::thread::Builder::new()
            .name("waku-idle-reaper".into())
            .spawn(move || {
                let retire_employees = || {
                    let now = crate::model::unix_time();
                    if let Err(error) = boss.retire_expired(now) {
                        eprintln!("could not retire finished Boss employees: {error:#}");
                    }
                    if let Err(error) = boss.archive_graced_plans(now) {
                        eprintln!("could not archive graced Boss plans: {error:#}");
                    }
                };
                // A pressure shed pass just ran — shed at most once per
                // cooldown so a persistent-pressure stream cannot churn
                // through teardown-and-reopen cycles.
                let mut last_pressure_shed: Option<std::time::Instant> = None;
                loop {
                    let shed = |under_pressure: bool| {
                        let evicted = reap_idle_runtimes(
                            &sessions,
                            &task_state,
                            &settings,
                            &agent,
                            &lifecycles,
                            &repo_maps,
                            under_pressure,
                        );
                        // One table walk for the pass, before any driver is stopped.
                        let table = (!evicted.is_empty())
                            .then(crate::stats::process_table)
                            .flatten();
                        for (session_id, runtime_id, driver) in evicted {
                            if let Some(backend) = backend.upgrade() {
                                backend.memory_guard.track_idle_eviction(
                                    session_id,
                                    runtime_id,
                                    under_pressure,
                                    table.as_ref(),
                                );
                            }
                            evict_idle_runtime(session_id, runtime_id, driver, &events);
                        }
                    };
                    let Some(pressure) = &pressure else {
                        std::thread::sleep(IDLE_REAPER_INTERVAL);
                        shed(false);
                        retire_employees();
                        continue;
                    };
                    crossbeam_channel::select! {
                        recv(pressure) -> _ => {
                            if last_pressure_shed.is_none_or(|at| {
                                at.elapsed() >= PRESSURE_SHED_COOLDOWN
                            }) {
                                last_pressure_shed = Some(std::time::Instant::now());
                                shed(true);
                            }
                            retire_employees();
                        }
                        recv(crossbeam_channel::after(IDLE_REAPER_INTERVAL)) -> _ => {
                            shed(false);
                            retire_employees();
                        }
                    }
                }
            });
    }

    fn set_review_notifier(&self, notifier: crate::share::ReviewNotifier) {
        self.share.set_review_notifier(notifier);
    }

    fn set_session_streamer(&self, streamer: crate::share::SessionStreamer) {
        self.share.set_session_streamer(streamer);
    }

    fn set_friend_session_sink(&self, sink: crate::share::FriendSessionSink) {
        self.share.set_friend_session_sink(sink);
    }

    fn trigger_automation_webhook(
        &self,
        automation_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<waku_protocol::automations::AutomationRun>> {
        self.automations.trigger_webhook(automation_id, key)
    }

    fn handle(
        &self,
        request: Request,
        events: EventSink,
        agent: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload> {
        self.handle_with_cancellation(
            request,
            events,
            agent,
            &crate::server::RuntimeCancellation::default(),
        )
    }

    fn handle_with_cancellation(
        &self,
        request: Request,
        events: EventSink,
        agent: Option<Uuid>,
        cancellation: &crate::server::RuntimeCancellation,
    ) -> anyhow::Result<ResponsePayload> {
        let Request {
            request_id,
            session_id,
            runtime_id,
            command,
        } = request;
        let recovery_prompt = matches!(&command, Command::ResumeLostTurnPrompt { .. });
        let recovery_cancel = match &command {
            Command::CancelRecoveryTurn {
                turn_id,
                history_generation,
                metadata_revision,
            } => {
                Some((*turn_id, *history_generation, *metadata_revision))
            }
            _ => None,
        };
        anyhow::ensure!(
            recovery_cancel.is_none() || agent.is_none(),
            "task Stop requires user authority"
        );
        let (command, prompt_configuration, prompt_presentation, rewind_prompt_guard) =
            match command {
                Command::CancelRecoveryTurn { .. } => (Command::Cancel, None, None, None),
                Command::PromptWithConfiguration {
                    configuration,
                    prompt,
                    turn_id,
                    message_id,
                    hidden,
                    attachments,
                    presentation,
                } => (
                    Command::Prompt {
                        runtime_mode: Some(configuration.options.mode),
                        prompt,
                        turn_id,
                        message_id,
                        hidden,
                        attachments,
                    },
                    Some(configuration),
                    if hidden { None } else { presentation },
                    None,
                ),
                Command::RewindReplacementPrompt {
                    configuration,
                    prompt,
                    turn_id,
                    message_id,
                    attachments,
                    presentation,
                    history_generation,
                    metadata_revision,
                    expected_turns,
                    project_id,
                    workspace,
                    cwd,
                } => (
                    Command::Prompt {
                        runtime_mode: Some(configuration.options.mode),
                        prompt,
                        turn_id: Some(turn_id),
                        message_id: Some(message_id),
                        hidden: false,
                        attachments,
                    },
                    Some(configuration),
                    presentation,
                    Some(super::events::RewindPromptGuard {
                        history_generation,
                        metadata_revision,
                        expected_turns,
                        project_id,
                        workspace,
                        cwd,
                        resume_cursor: None,
                    }),
                ),
                Command::ResumeLostTurnPrompt {
                    configuration,
                    provider_cursor,
                    turn_id,
                    message_id,
                    history_generation,
                    metadata_revision,
                    expected_turns,
                    project_id,
                    workspace,
                    cwd,
                } => (
                    Command::Prompt {
                        runtime_mode: Some(configuration.options.mode),
                        prompt: "Continue the current task if able.".to_owned(),
                        turn_id: Some(turn_id),
                        message_id: Some(message_id),
                        hidden: true,
                        attachments: Vec::new(),
                    },
                    Some(configuration),
                    None,
                    Some(super::events::RewindPromptGuard {
                        history_generation,
                        metadata_revision,
                        expected_turns,
                        project_id,
                        workspace,
                        cwd,
                        resume_cursor: Some(provider_cursor),
                    }),
                ),
                command => (command, None, None, None),
            };
        let request = Request {
            request_id,
            session_id,
            runtime_id,
            command,
        };
        let _admission = self.idle_shutdown.enter()?;
        if agent.is_some_and(|id| self.boss.is_counsel(id)) {
            anyhow::ensure!(
                self.counsel_enabled(),
                "Counsel is disabled by the experiment setting"
            );
            anyhow::ensure!(
                matches!(
                    &request.command,
                    Command::Boss { .. }
                        | Command::AgentReadSession { .. }
                        | Command::AgentPrompt { .. }
                        | Command::AgentSearchSessions { .. }
                        | Command::AgentHistorySearch { .. }
                        | Command::AgentListModels
                        | Command::AgentAsk { .. }
                ),
                "Counsel can read work, propose recommendations, and relay human instructions"
            );
        }
        if agent.is_some_and(|caller| {
            self.boss.employee(caller).is_some_and(|employee| {
                employee.work_goal == waku_protocol::boss::EmployeeGoal::Assistant
            })
        }) {
            use waku_protocol::boss::BossOperation;
            anyhow::ensure!(
                matches!(
                    &request.command,
                    Command::AgentReadSession { .. }
                        | Command::AgentSearchSessions { .. }
                        | Command::AgentHistorySearch { .. }
                        | Command::AgentProjectMap { .. }
                        | Command::Boss {
                            operation: BossOperation::ReadFile { .. }
                                | BossOperation::Transcript { .. }
                                | BossOperation::ReportBlocker { .. }
                                | BossOperation::Context
                                | BossOperation::View
                                | BossOperation::Roster
                        }
                ),
                "an Assistant can read context and report blockers"
            );
        }
        // Conditional sidebar edits and older user metadata paths share an
        // ordering boundary. Reentrant because the receipt path delegates to
        // the existing metadata/Boss handlers on this same thread.
        let _sidebar_order = matches!(
            &request.command,
            Command::ApplySidebarIntent { .. }
                | Command::UpdateTaskMetadata { .. }
                | Command::SwitchSessionProvider { .. }
                | Command::SaveTaskState { .. }
                | Command::Boss {
                    operation: waku_protocol::boss::BossOperation::ArchiveDeliverable { .. }
                        | waku_protocol::boss::BossOperation::PinDeliverable { .. }
                        | waku_protocol::boss::BossOperation::SweepDeliverable { .. }
                        | waku_protocol::boss::BossOperation::DismissDeliverable { .. }
                        | waku_protocol::boss::BossOperation::PublishDeliverable { .. }
                }
        )
        .then(|| self.sidebar_intent_order.lock());
        let session_id = request.session_id;
        let runtime_id = request.runtime_id;
        // A scoped credential minted for a retired Boss generation carries
        // no authority: the pointer — not the credential — defines who may
        // coordinate, so every command through it is denied outright.
        if let Some(caller) = agent
            && self.boss_fenced_chat(caller)
        {
            bail!(
                "credential belongs to a fenced Boss generation; the active chat owns coordination"
            );
        }
        if let Some(caller) = agent
            && self.boss.is_boss_principal(caller)
        {
            self.ensure_coordinator_available(caller)?;
        }
        // Fenced chats keep accepting durable input for recovery. Healthy
        // chats use the normal prompt path, including PromptSubmitted and delivery.
        if rewind_prompt_guard.is_some() && self.boss_incident_fenced(session_id) {
            bail!("the task is fenced while its history is reconciled");
        }
        if self.boss.is_boss_principal(session_id)
            && self.boss_incident_fenced(session_id)
            && let Command::Prompt {
                prompt,
                message_id,
                attachments,
                hidden,
                ..
            } = &request.command
        {
            let mut queued = crate::model::QueuedMessage::new(prompt);
            queued.configuration = prompt_configuration.clone();
            queued.id = message_id.unwrap_or(request.request_id);
            anyhow::ensure!(!queued.id.is_nil(), "coordinator input identity missing");
            queued.attachments = attachments.clone();
            queued.hidden = *hidden;
            let mut state = self.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|s| s.id == session_id)
                .ok_or_else(|| anyhow!("coordinator session unavailable"))?;
            self.task_store.hydrate(session)?;
            anyhow::ensure!(
                session.archived_at.is_none(),
                "coordinator session archived"
            );
            if let Some(existing) = session.queued_messages.iter().find(|m| m.id == queued.id) {
                anyhow::ensure!(
                    existing.content == queued.content
                        && existing.attachments == queued.attachments
                        && existing.hidden == queued.hidden
                        && existing.configuration == queued.configuration,
                    "coordinator input identity conflict"
                );
            } else if let Some(existing) = session.messages.iter().find(|m| m.id == queued.id) {
                anyhow::ensure!(
                    existing.content == queued.content
                        && existing.attachments == queued.attachments,
                    "coordinator input identity conflict"
                );
            } else {
                session.queued_messages.push(queued);
            }
            // Ack follows durable storage, including retries after save failure.
            state.mark_session_dirty(session_id);
            self.task_store.save(&mut state)?;
            drop(state);
            self.notify_task_state();
            return Ok(ResponsePayload::Ack);
        }
        if self.boss.employee(session_id).is_some_and(|employee| {
            employee.work_goal == waku_protocol::boss::EmployeeGoal::Assistant
        }) {
            anyhow::ensure!(
                prompt_configuration.is_none()
                    && !matches!(
                        &request.command,
                        Command::Respond { .. }
                            | Command::RunComputerTool { .. }
                            | Command::ApplyOptions { .. }
                            | Command::Goal { .. }
                    ),
                "an Assistant cannot change runtime permissions, approve elevated access, or use computer controls"
            );
        }
        if let Command::Respond { request_id, .. } = &request.command
            && request_id.starts_with(waku_protocol::PLAN_FINALIZE_REQUEST_PREFIX)
        {
            anyhow::ensure!(
                agent.is_none(),
                "only a human client can answer plan approval"
            );
            anyhow::ensure!(
                self.sessions
                    .lock()
                    .get(&session_id)
                    .is_some_and(|entry| entry.runtime_id == runtime_id),
                "plan approval belongs to a different or stopped runtime"
            );
        }
        let boss_steer_command = matches!(&request.command, Command::Steer { hidden: false, .. });
        let boss_chat_command = matches!(
            &request.command,
            Command::Start { .. }
                | Command::StartIfAbsent { .. }
                | Command::Prompt { .. }
                | Command::Steer { hidden: false, .. }
        ) && {
            let identity = self.boss.identity_and_session().0.id;
            self.task_state.lock().sessions.iter().any(|session| {
                session.id == session_id
                    && session.boss_managed
                    && session.project_id == identity
                    && session.planning.is_none()
            })
        };
        // A Boss rotation or summon can hold the operation lock while it
        // waits on other session state; the chat must fail fast rather than
        // park behind it until the client's request timeout fires.
        let _boss_chat_guard = if boss_chat_command {
            Some(
                self.boss
                    .try_operation_guard(std::time::Duration::from_secs(30))
                    .ok_or_else(|| {
                        anyhow!("the Boss is busy applying a background operation; retry shortly")
                    })?,
            )
        } else {
            None
        };
        if boss_chat_command {
            self.recover_archived_active_boss_chat()?;
            if !boss_steer_command {
                anyhow::ensure!(
                    self.task_state.lock().sessions.iter().any(|session| {
                        session.id == session_id && session.archived_at.is_none()
                    }),
                    "task is archived; reopen it before steering"
                );
            }
        }
        let only_if_absent = matches!(&request.command, Command::StartIfAbsent { .. });
        match request.command {
            Command::Boss { operation } => Ok(ResponsePayload::Boss {
                result: self.submit_boss_operation(agent, operation, &events)?,
            }),
            Command::EmployeeComposerPrompt {
                viewed_employee_id,
                submission_id,
                prompt,
                delivery,
            } => {
                anyhow::ensure!(
                    agent.is_none(),
                    "employee composer intent requires a human client"
                );
                anyhow::ensure!(
                    session_id == viewed_employee_id,
                    "composer target differs from viewed employee"
                );
                Ok(ResponsePayload::Boss {
                    result: self.employee_composer_prompt(
                        session_id,
                        submission_id,
                        prompt,
                        delivery,
                        &events,
                    )?,
                })
            }
            Command::ClaimManagedGoalTurn { goal_id, turn_id } => {
                let mut claims = self.managed_goal_claims.lock();
                let claimed = claim_managed_goal_turn(&mut claims, session_id, goal_id, turn_id);
                Ok(ResponsePayload::ManagedGoalTurnClaimed { claimed })
            }
            Command::SetTaskView {
                detail,
                generation,
                payloads,
            } => {
                if session_id.is_nil() {
                    events.set_task_view(false, generation, payloads);
                    return Ok(ResponsePayload::Ack);
                }
                // Event forwarding holds this same gate through projection
                // and publication. The targeted snapshot precedes every delta
                // produced after the observation changes.
                let lifecycle = self.runtime_lifecycles.session(session_id);
                let _owner = phase("taskView.lifecycleLock", || lifecycle.lock());
                if !self
                    .sessions
                    .lock()
                    .get(&session_id)
                    .is_some_and(|entry| entry.runtime_id == runtime_id)
                {
                    // Releasing an interest is connection-scoped, not a
                    // mutation of the retired runtime. Keep its generation
                    // fence even if that runtime has already disappeared.
                    if !detail
                        && self
                            .task_state
                            .lock()
                            .sessions
                            .iter()
                            .any(|session| session.id == session_id)
                    {
                        events.set_task_view(false, generation, payloads);
                    }
                    return Ok(ResponsePayload::Ack);
                }
                let mut state = phase("taskView.stateLock", || self.task_state.lock());
                // A compact viewer never receives a transcript-bearing
                // snapshot — it materializes through `readTranscriptWindow`,
                // so subscribing must not hydrate. Its snapshot stays the
                // summary shape; turns and queue arrive inside the window.
                let compact =
                    payloads == waku_protocol::transcript::TaskViewPayloadInterest::Compact;
                let locate = |state: &PersistedState| {
                    state
                        .sessions
                        .iter()
                        .position(|s| s.id == session_id)
                        .ok_or_else(|| anyhow!("task no longer exists"))
                };
                let mut index = locate(&state)?;
                while !compact && !state.sessions[index].detail_loaded {
                    let history_generation = state.sessions[index].history_generation;
                    // The lifecycle gate stays held. Other RPCs can still edit
                    // the catalog, so only merge into the current resident row.
                    drop(state);
                    let stored = phase("taskView.hydrate", || {
                        self.task_store.load_session_detail(session_id)
                    });
                    #[cfg(test)]
                    if let Some(read) = self.runtime_lifecycles.task_view_detail_read.lock().clone()
                    {
                        read();
                    }
                    state = phase("taskView.stateLock", || self.task_state.lock());
                    index = locate(&state)?;
                    let current = &mut state.sessions[index];
                    if current.detail_loaded {
                        break;
                    }
                    if current.history_generation != history_generation {
                        continue;
                    }
                    if let Some(stored) = stored? {
                        anyhow::ensure!(
                            stored.history_generation == history_generation,
                            "stored detail belongs to a different task history generation"
                        );
                        crate::persistence::apply_session_detail(current, stored);
                    } else {
                        current.detail_loaded = true;
                    }
                }
                let session = &state.sessions[index];
                let settle = !session.status.is_busy();
                let mut snapshot = if (detail || settle) && !compact {
                    session.clone()
                } else {
                    let mut summary = session.list_projection();
                    summary.turns = session.turns.last().cloned().into_iter().collect();
                    summary.queued_messages = session.queued_messages.clone();
                    summary
                };
                snapshot.runtime_event_cursor = None;
                drop(state);
                if !events.set_task_view(detail, generation, payloads) {
                    return Ok(ResponsePayload::Ack);
                }
                events.send_to(
                    events.source_subscriber_id(),
                    event_to_wire(DriverEvent::TaskViewSnapshot {
                        session: Box::new(snapshot),
                        detail,
                        settle,
                    })?,
                );
                events.restore_task_attention();
                if detail {
                    events.restore_task_output()?;
                }
                Ok(ResponsePayload::Ack)
            }
            Command::AttachSession => {
                // A runtime-ended event can immediately trigger a client's
                // reattach. Wait for teardown to finish before reporting
                // whether the old runtime or its successor still exists.
                let lifecycle = self.runtime_lifecycles.session(session_id);
                let _owner = lifecycle.lock();
                let sessions = self.sessions.lock();
                let Some(entry) = sessions.get(&session_id) else {
                    return Ok(ResponsePayload::SessionRuntime {
                        runtime_id: None,
                        supports_steer: false,
                        supports_user_input_actions: false,
                    });
                };
                Ok(ResponsePayload::SessionRuntime {
                    runtime_id: Some(entry.runtime_id),
                    supports_steer: entry.driver.supports_steer(),
                    supports_user_input_actions: entry.driver.supports_user_input_actions(),
                })
            }
            Command::GetSettings => Ok(ResponsePayload::Settings {
                settings: self.settings.get(),
            }),
            Command::GetDaemonStats => {
                let (current, previous_boot, previous_boot_clean) = self.stats.snapshot();
                Ok(ResponsePayload::DaemonStats {
                    current,
                    previous_boot,
                    previous_boot_clean,
                })
            }
            Command::GetFriends => {
                // Reading friends state means this install wants to be
                // reachable — incoming requests and offers can only
                // arrive while the endpoint is up.
                self.share.kickstart();
                Ok(ResponsePayload::Friends {
                    state: self.share.state(),
                })
            }
            Command::GetPairing => Ok(ResponsePayload::Pairing {
                state: self.pairing.state(),
            }),
            Command::RespondPairRequest { request_id, accept } => {
                self.pairing.respond(request_id, accept)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RevokePairedClient { client_id } => {
                self.pairing.revoke(client_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::GetAutomations => Ok(ResponsePayload::Automations {
                state: self.automations.document(),
            }),
            Command::UpsertAutomation { input } => Ok(ResponsePayload::Automation {
                automation: self.automations.upsert(input)?,
            }),
            Command::RemoveAutomation { automation_id } => {
                self.automations.remove(automation_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RunAutomationNow { automation_id } => Ok(ResponsePayload::AutomationRun {
                run: self.automations.run_now(automation_id)?,
            }),
            Command::SendFriendRequest { code, name } => {
                self.share.send_friend_request(code, name)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RespondFriendRequest { node_id, accept } => {
                self.share.respond_friend_request(node_id, accept)?;
                Ok(ResponsePayload::Ack)
            }
            Command::WithdrawFriendRequest { node_id } => {
                self.share.withdraw_friend_request(node_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RemoveFriend { node_id } => {
                self.share.remove_friend(node_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SendFileToFriend {
                node_id,
                path,
                title,
                note,
            } => {
                self.share.send_file(node_id, path, title, note)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SendMessageToFriend { node_id, text } => {
                self.share.send_chat(node_id, text)?;
                Ok(ResponsePayload::Ack)
            }
            Command::CancelTransfer { transfer_id } => {
                self.share.cancel_transfer(transfer_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::ProbeFriend { node_id } => {
                self.share.probe_friend(node_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SetFriendDisplayName { name } => {
                self.share.set_display_name(name)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SetFriendNickname { node_id, nickname } => {
                self.share.set_friend_nickname(node_id.clone(), nickname)?;
                self.rename_friend_sessions(&node_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::GetProjectSyncInfo { project_path } => {
                let (origin_url, branch) = waku_vcs::project_sync::info(&project_path)?;
                Ok(ResponsePayload::ProjectSyncInfo {
                    project_path,
                    origin_url,
                    branch,
                })
            }
            Command::PushProjectSync {
                project_path,
                origin_url,
                branch,
            } => {
                waku_vcs::project_sync::push(&project_path, &origin_url, &branch)?;
                self.share.notify_push(origin_url, vec![branch]);
                Ok(ResponsePayload::Ack)
            }
            Command::PullProjectSync {
                origin_url,
                branch,
                check_only,
            } => {
                let paths = self
                    .task_state
                    .lock()
                    .projects
                    .iter()
                    .filter(|project| !project.temporary && !project.is_projectless())
                    .map(|project| project.path.clone())
                    .collect::<Vec<_>>();
                let path = waku_vcs::project_sync::matching_project(&paths, &origin_url)?;
                waku_vcs::project_sync::pull(&path, &origin_url, &branch, check_only)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SyncProjectWithFriend {
                node_id,
                project_path,
            } => {
                self.share.sync_project(node_id, project_path)?;
                Ok(ResponsePayload::Ack)
            }
            Command::ShareProjectWithFriend {
                node_id,
                project_path,
            } => {
                self.share.share_project(node_id, project_path)?;
                Ok(ResponsePayload::Ack)
            }
            Command::UnshareProjectWithFriend {
                node_id,
                origin_url,
            } => {
                self.share.unshare_project(node_id, origin_url)?;
                Ok(ResponsePayload::Ack)
            }
            Command::EnableFriendSync {
                node_id,
                origin_url,
            } => {
                self.share.enable_sync(node_id, origin_url)?;
                Ok(ResponsePayload::Ack)
            }
            Command::DisableFriendSync { link_id } => {
                self.share.disable_sync(link_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::SetFriendSyncConfig {
                link_id,
                auto_push,
                enabled_branches,
            } => {
                self.share
                    .set_sync_config(link_id, auto_push, enabled_branches)?;
                Ok(ResponsePayload::Ack)
            }
            Command::FriendSyncNow { link_id, branch } => {
                self.share.sync_now(link_id, branch)?;
                Ok(ResponsePayload::Ack)
            }
            Command::FriendSyncAlertAction { alert_id, action } => {
                self.share.sync_alert_action(alert_id, action)?;
                Ok(ResponsePayload::Ack)
            }
            Command::GetFriendSyncBranches { link_id } => {
                let (branches, default_branch) = self.share.get_sync_branches(link_id.clone())?;
                Ok(ResponsePayload::FriendSyncBranches {
                    link_id,
                    branches,
                    default_branch,
                })
            }
            Command::SetFriendSessionSharing {
                node_id,
                origin_url,
                enabled,
            } => {
                self.share
                    .set_session_sharing(node_id, origin_url, enabled)?;
                Ok(ResponsePayload::Ack)
            }
            Command::GetFriendSessions {
                node_id,
                origin_url,
            } => {
                let sessions = self.share.friend_sessions(node_id, origin_url)?;
                Ok(ResponsePayload::FriendSessions { sessions })
            }
            Command::WatchFriendSession {
                node_id,
                origin_url,
                session_id,
            } => {
                let session = self
                    .share
                    .watch_friend_session(node_id, origin_url, session_id)?;
                Ok(ResponsePayload::FriendSession {
                    session: Box::new(session),
                })
            }
            Command::UnwatchFriendSession { session_id } => {
                self.share.unwatch_friend_session(session_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::UpdateSettings { settings } => {
                let boss_was_enabled = self.settings.get().boss_experiment_enabled;
                let revoked_app_grant =
                    self.settings
                        .get()
                        .computer_use_allowed_apps
                        .iter()
                        .any(|grant| {
                            grant.verified
                                && !settings
                                    .computer_use_allowed_apps
                                    .iter()
                                    .any(|next| next.verified && next.bundle_id == grant.bundle_id)
                        });
                let computer_use_enabled = crate::computer_use::resolve_enabled(
                    settings.computer_use_enabled,
                    settings.computer_use_experiment_enabled,
                );
                let mut settings = settings;
                // Inference credentials are write-only on the wire: move any
                // submitted keys into the secret store and rebuild the
                // `credential_configured` flags before the document persists
                // or echoes back to clients.
                crate::inference::absorb(&mut settings, &self.inference_secrets);
                self.settings.replace(settings)?;
                if boss_was_enabled && !self.settings.get().boss_experiment_enabled {
                    self.boss.deactivate();
                }
                self.apply_wake_setting();
                crate::integrations::deliver::sync_file_providers(
                    &self.settings.get(),
                    &self.integrations,
                );
                crate::driver::set_computer_use_enabled_for_runtimes(computer_use_enabled);
                if revoked_app_grant {
                    crate::driver::revoke_computer_app_grants_for_runtimes();
                }
                events.settings_changed(self.settings.get());
                Ok(ResponsePayload::Ack)
            }
            Command::UpsertCustomCommand { command } => {
                self.require_agent_settings(agent)?;
                let commands = self.upsert_custom_command(agent, command)?;
                events.settings_changed(self.settings.get());
                Ok(ResponsePayload::CustomCommands { commands })
            }
            Command::RemoveCustomCommand { id, name } => {
                self.require_agent_settings(agent)?;
                let commands = self.remove_custom_command(id, name)?;
                events.settings_changed(self.settings.get());
                Ok(ResponsePayload::CustomCommands { commands })
            }
            Command::ListCustomCommands => {
                self.require_agent_settings(agent)?;
                Ok(ResponsePayload::CustomCommands {
                    commands: self.settings.get().custom_commands,
                })
            }
            Command::ListIntegrations => Ok(ResponsePayload::Integrations {
                snapshots: self.integrations.snapshots(),
            }),
            Command::ConnectIntegration {
                id,
                variant_id,
                providers,
                api_key,
            } => {
                self.integrations
                    .connect(&id, &variant_id, providers, api_key, &events)?;
                crate::integrations::deliver::sync_file_providers(
                    &self.settings.get(),
                    &self.integrations,
                );
                Ok(ResponsePayload::Ack)
            }
            Command::SetIntegrationProviders { id, providers } => {
                self.integrations.set_providers(&id, providers)?;
                crate::integrations::deliver::sync_file_providers(
                    &self.settings.get(),
                    &self.integrations,
                );
                events.settings_changed(self.settings.get());
                Ok(ResponsePayload::Ack)
            }
            Command::DisconnectIntegration { id } => {
                self.integrations.disconnect(&id)?;
                crate::integrations::deliver::sync_file_providers(
                    &self.settings.get(),
                    &self.integrations,
                );
                events.settings_changed(self.settings.get());
                Ok(ResponsePayload::Ack)
            }
            Command::StartIntegrationAuth { id } => {
                self.integrations.begin_auth(&id, &events)?;
                Ok(ResponsePayload::Ack)
            }
            Command::ProbeProvider {
                provider,
                binary_override,
                discover_models,
                probe_version,
            } => {
                if discover_models || probe_version {
                    ensure_shell_environment();
                }
                // The Codex CLI can be updated while its daemon stays open.
                // Refresh its shell lookup at the normal cadence so the next
                // model or version probe can resolve the newly installed CLI.
                if (!discover_models && !probe_version) || provider == ProviderKind::Codex {
                    crate::command_env::refresh_shell_environment_if_stale();
                }
                let mut probe = match binary_override.as_deref() {
                    override_value if discover_models || probe_version => {
                        crate::model::provider_probe(provider, override_value)
                    }
                    override_value => crate::model::cached_provider_probe(provider, override_value),
                };
                let version = probe_version
                    .then(|| {
                        probe
                            .path
                            .as_deref()
                            .and_then(crate::model::probe_provider_version)
                    })
                    .flatten();
                if discover_models {
                    probe = crate::model::discover_provider_models(probe);
                }
                Ok(ResponsePayload::ProviderProbe { probe, version })
            }
            Command::SandboxSignIn { provider } => {
                // The sign-in VM needs the provider checkpoint — build it if
                // this is the provider's first sandboxed touch.
                crate::sandbox::ensure_sign_in_image(provider)?;
                let (program, args, cwd) =
                    crate::sandbox::sign_in_invocation(provider, &self.data_dir)?;
                Ok(ResponsePayload::SandboxSignIn { program, args, cwd })
            }
            Command::SandboxAuthStatus { provider } => Ok(ResponsePayload::SandboxAuthStatus {
                signed_in: crate::sandbox::sandbox_signed_in(provider, &self.data_dir),
            }),
            Command::FetchPlanUsage {
                provider,
                binary_override,
                cli_version,
            } => {
                let usage = match provider {
                    crate::model::ProviderKind::Claude => Some(
                        crate::usage::fetch_claude_plan_usage(cli_version.as_deref())?,
                    ),
                    crate::model::ProviderKind::Codex => {
                        Some(crate::usage::fetch_codex_plan_usage()?)
                    }
                    crate::model::ProviderKind::OpenCode => {
                        crate::usage::fetch_opencode_go_plan_usage()?
                    }
                    crate::model::ProviderKind::Grok => {
                        ensure_shell_environment();
                        let probe = match binary_override.as_deref() {
                            override_value => {
                                crate::model::provider_probe(provider, override_value)
                            }
                        };
                        let binary = probe.path.ok_or_else(|| anyhow!("grok is not installed"))?;
                        Some(crate::usage::fetch_grok_plan_usage(&binary)?)
                    }
                    // These fetchers resolve env tokens and PATH-resolved CLIs
                    // (`gh`, `amp`), so the login-shell environment must be
                    // loaded first — same reason Grok refreshes it.
                    crate::model::ProviderKind::Copilot => {
                        ensure_shell_environment();
                        crate::usage::fetch_copilot_plan_usage()?
                    }
                    crate::model::ProviderKind::Muse => {
                        ensure_shell_environment();
                        crate::usage::fetch_muse_plan_usage()?
                    }
                    crate::model::ProviderKind::Droid => {
                        ensure_shell_environment();
                        crate::usage::fetch_droid_plan_usage()?
                    }
                    crate::model::ProviderKind::Kimi => {
                        ensure_shell_environment();
                        crate::usage::fetch_kimi_plan_usage()?
                    }
                    crate::model::ProviderKind::Cursor => {
                        ensure_shell_environment();
                        crate::usage::fetch_cursor_plan_usage()?
                    }
                    crate::model::ProviderKind::Amp => {
                        // `AMP_API_KEY` never reaches the probe; the CLI is
                        // only resolved when the fetch needs `amp usage`.
                        ensure_shell_environment();
                        crate::usage::fetch_amp_plan_usage(
                            crate::model::provider_probe(provider, binary_override.as_deref())
                                .path
                                .as_deref(),
                        )?
                    }
                    _ => bail!("provider has no plan usage fetcher"),
                };
                Ok(ResponsePayload::PlanUsage { usage })
            }
            Command::ConsumeCodexResetCredit { redeem_request_id } => {
                let Some(_redeem) = self.codex_reset_credit_lock.try_lock() else {
                    bail!("a Codex reset credit redemption is already in flight");
                };
                let outcome = crate::usage::consume_codex_reset_credit(&redeem_request_id)?;
                // Whatever the verdict, the account view may have moved —
                // a spent, missing, or stale credit all surface in the same
                // re-read, which is also how a successful spend confirms.
                let usage = crate::usage::fetch_codex_plan_usage().ok();
                Ok(ResponsePayload::CodexResetCredit { outcome, usage })
            }
            Command::ProbeComputerPermissions { prompt } => {
                // Probing installs and launches the helper app, so it obeys
                // the same experiment opt-in as starting a runtime.
                if !self.settings.get().computer_use_experiment_enabled {
                    bail!("Goddard Computer Use is not enabled in this daemon's settings");
                }
                Ok(ResponsePayload::ComputerPermissions {
                    permissions: crate::computer_use::probe_permissions(prompt)?,
                })
            }
            Command::Evaluate {
                state,
                questions,
                feature,
                timeout_secs,
            } => Ok(ResponsePayload::Evaluation {
                evaluation: evaluate_with_feature(
                    &self.settings,
                    &self.inference_secrets,
                    state,
                    questions,
                    feature.as_deref().unwrap_or("evaluate"),
                    timeout_secs,
                )?,
            }),
            Command::GetWhistleStatus => {
                let (available, downloaded) = crate::whistle::status();
                Ok(ResponsePayload::WhistleStatus {
                    available,
                    downloaded,
                })
            }
            Command::DownloadWhistleModel => {
                crate::whistle::download_model()?;
                let (available, downloaded) = crate::whistle::status();
                Ok(ResponsePayload::WhistleStatus {
                    available,
                    downloaded,
                })
            }
            Command::Transcribe {
                pcm,
                language,
                keywords,
            } => {
                let (text, language, words) = crate::whistle::transcribe(pcm, language, keywords)?;
                Ok(ResponsePayload::Transcription {
                    text,
                    language,
                    words,
                })
            }
            Command::TestEvalConnection { settings } => {
                // The probe's staged fields are unsaved edits — they win over
                // the stored credential, which fills whatever the pane left
                // blank.
                let mut settings = settings;
                crate::inference::hydrate_eval(
                    &mut settings,
                    &self.settings.get(),
                    &self.inference_secrets,
                );
                Ok(ResponsePayload::Evaluation {
                    evaluation: crate::eval::probe(&settings)?,
                })
            }
            Command::GetInferenceCredential { provider } => {
                Ok(ResponsePayload::InferenceCredential {
                    credential: crate::inference::read_credential(
                        &self.inference_secrets,
                        provider,
                    ),
                })
            }
            Command::RouteTask {
                prompt,
                project,
                candidates,
                last_used,
            } => {
                let settings = self.settings.get();
                let eval = crate::inference::resolve_eval(&settings, &self.inference_secrets);
                let run = crate::routing::route_task(
                    eval.as_ref(),
                    &settings.route_classes,
                    &prompt,
                    project.as_deref(),
                    &candidates,
                    last_used.as_ref(),
                );
                crate::eval::append_decision_log(&crate::eval::default_log_path(), &run.record);
                Ok(ResponsePayload::RouteDecision {
                    decision: run.decision,
                })
            }
            Command::RecordRouteOverride { session_id, target } => {
                let mut record = crate::eval::EvalDecisionRecord::empty("route-override");
                record.session_id = Some(session_id);
                record.resolved_provider = Some(target.provider);
                record.resolved_model = target.model;
                record.reason = Some("user-override".to_owned());
                crate::eval::append_decision_log(&crate::eval::default_log_path(), &record);
                Ok(ResponsePayload::Ack)
            }
            Command::RecordRouteClass {
                session_id,
                class,
                target,
                provider_map,
            } => {
                let mut record = crate::eval::EvalDecisionRecord::empty("route-class");
                record.session_id = Some(session_id);
                record.class = Some(class.id().to_owned());
                record.resolved_provider = Some(target.provider);
                record.resolved_model = target.model;
                record.resolved_effort = target.effort;
                record.reason = Some(
                    if provider_map {
                        "provider-class-map"
                    } else {
                        "global-class-map"
                    }
                    .to_owned(),
                );
                crate::eval::append_decision_log(&crate::eval::default_log_path(), &record);
                Ok(ResponsePayload::Ack)
            }
            Command::LoadEvalUsage => Ok(ResponsePayload::EvalUsage {
                stats: crate::eval::usage_stats(&crate::eval::default_log_path()),
            }),
            Command::LoadUsageHistory {
                window,
                project_roots,
            } => {
                let rates = crate::usage_history::load_rate_table(&self.usage_rates_dir);
                let history = crate::usage_history::scan(
                    &mut self.usage_scan_cache.lock(),
                    &rates,
                    window,
                    &project_roots,
                );
                Ok(ResponsePayload::UsageHistory { history })
            }
            Command::LoadSkills { projects } => {
                let locations = crate::skills::skill_locations(&projects);
                Ok(ResponsePayload::SkillsCatalog {
                    catalog: crate::skills::scan_skills(&locations),
                })
            }
            Command::SetSkillsEnabled { dirs, enabled } => {
                for dir in dirs {
                    crate::skills::set_skill_enabled(&dir, enabled)
                        .map_err(|error| anyhow!(error))?;
                }
                Ok(ResponsePayload::Ack)
            }
            Command::TrashSkills { dirs } => {
                crate::skills::trash_skills(&dirs).map_err(|error| anyhow!(error))?;
                Ok(ResponsePayload::Ack)
            }
            Command::LoadTaskState => {
                self.purge_expired_archived_sessions();
                self.start_scratch_sweep();
                self.start_archive_detail_prune();
                let boss = self.boss.document();
                // Boss-managed rows ride the catalog even unstarted — a
                // queued or retired employee's retained task shell is what
                // its Boss row selects. Other unstarted rows are client drafts:
                // cataloguing one would project a phantom "New task"
                // skeleton to every client.
                let managed = |session_id: Uuid| {
                    boss.session_id == Some(session_id)
                        || boss
                            .employees
                            .iter()
                            .chain(boss.retired_employees.iter())
                            .any(|employee| employee.session_id == session_id)
                        || boss
                            .planning
                            .iter()
                            .any(|plan| plan.session_id == session_id)
                };
                let state = self.task_state.lock();
                Ok(ResponsePayload::TaskState {
                    projects: state
                        .projects
                        .iter()
                        .filter(|project| project.id != boss.identity.id)
                        .cloned()
                        .collect(),
                    sessions: state
                        .sessions
                        .iter()
                        .filter(|session| {
                            session.has_started() || session.boss_managed || managed(session.id)
                        })
                        .map(|session| {
                            let mut projection = session.list_projection();
                            project_employee_selection(
                                &mut projection,
                                boss.employees
                                    .iter()
                                    .find(|employee| employee.session_id == session.id),
                            );
                            projection
                        })
                        .collect(),
                    default_cwd: self.default_cwd.clone(),
                    projectless_root: crate::projectless::workspace_root(),
                })
            }
            Command::ApplySidebarIntent { intent } => {
                anyhow::ensure!(agent.is_none(), "sidebar edits require user authority");
                self.apply_sidebar_intent(intent, events)
            }
            Command::SaveLandingReceipt {
                history_generation,
                receipt,
                settled,
            } => {
                anyhow::ensure!(agent.is_none(), "landing receipts require user authority");
                self.save_landing_receipt(session_id, history_generation, *receipt, settled)?;
                Ok(ResponsePayload::Ack)
            }
            command @ (Command::SaveTaskState { .. } | Command::UpdateTaskMetadata { .. }) => {
                let metadata_only = matches!(&command, Command::UpdateTaskMetadata { .. });
                let (projects, sessions, session_tails, metadata_updates) = match command {
                    Command::SaveTaskState {
                        projects,
                        sessions,
                        session_tails,
                        ..
                    } => (projects, sessions, session_tails, Vec::new()),
                    Command::UpdateTaskMetadata { updates } => {
                        (Vec::new(), Vec::new(), Vec::new(), updates)
                    }
                    _ => unreachable!(),
                };
                anyhow::ensure!(
                    agent.is_none()
                        || !metadata_updates.iter().any(|update| matches!(
                            update.edit,
                            waku_protocol::task_metadata::TaskMetadataEdit::Configuration { .. }
                        )),
                    "configuration edits require user authority"
                );
                let active_runtimes = self
                    .sessions
                    .lock()
                    .iter()
                    .map(|(session_id, entry)| (*session_id, entry.runtime_id))
                    .collect::<HashMap<_, _>>();
                // Incremental saves carry only each session's appended tail;
                // the prefix comes from the resident session when it is
                // loaded and from the store's own read connection when it is
                // not — either way outside the merge lock.
                let mut tails: HashMap<Uuid, SessionDetailTail> = session_tails
                    .into_iter()
                    .map(|tail| (tail.session_id, tail))
                    .collect();
                let mut bases: HashMap<Uuid, AgentSession> = HashMap::new();
                if !tails.is_empty() {
                    let cold = {
                        let state = self.task_state.lock();
                        sessions
                            .iter()
                            .filter(|session| tails.contains_key(&session.id))
                            .filter(|session| {
                                !state.sessions.iter().any(|resident| {
                                    resident.id == session.id && resident.detail_loaded
                                })
                            })
                            .map(|session| session.id)
                            .collect::<Vec<_>>()
                    };
                    for session_id in cold {
                        if let Some(stored) = self.task_store.load_session_detail(session_id)? {
                            bases.insert(session_id, stored);
                        }
                    }
                }
                let mut newly_archived = Vec::new();
                let mut state = self.task_state.lock();
                // Registration and this admission check both run under task_state:
                // a save either completes its in-memory merge first or is refused
                // before any of its batch can race the rewind's snapshot.
                {
                    let rewinding = self.runtime_lifecycles.rewinding.lock();
                    for id in rewinding.iter() {
                        let Some(task) = state.sessions.iter().find(|task| task.id == *id) else {
                            continue;
                        };
                        let mut ancestor = Some(task.id);
                        for _ in 0..=state.sessions.len() {
                            let Some(current) = ancestor else { break };
                            anyhow::ensure!(
                                !sessions.iter().any(|item| item.id == current)
                                    && !metadata_updates
                                        .iter()
                                        .any(|update| update.session_id == current),
                                "task is rewinding; retry the save when it finishes"
                            );
                            let entry = state.sessions.iter().find(|item| item.id == current);
                            anyhow::ensure!(
                                current == task.id
                                    || !entry.is_some_and(|item| item.archived_at.is_some()),
                                "task is rewinding; retry the save when it finishes"
                            );
                            ancestor = entry.and_then(|item| item.side_chat_of);
                        }
                        if let Some(project) = state
                            .projects
                            .iter()
                            .find(|project| project.id == task.project_id)
                        {
                            anyhow::ensure!(
                                !projects
                                    .iter()
                                    .any(|item| item.id == project.id && item.path != project.path),
                                "task workspace is rewinding; retry the project save when it finishes"
                            );
                        }
                    }
                }
                let stable_sessions = self.task_store.stable_link_session_ids()?;
                let removed_project_ids = self.removed_project_ids.lock();
                for mut project in projects {
                    if removed_project_ids.contains(&project.id) {
                        continue;
                    }
                    if let Some(existing) = state
                        .projects
                        .iter_mut()
                        .find(|existing| existing.id == project.id)
                    {
                        preserve_daemon_project_fields(existing, &mut project);
                        *existing = project;
                    } else {
                        state.projects.push(project);
                    }
                }
                drop(removed_project_ids);
                let removed_session_ids = self.removed_session_ids.lock();
                let sessions = sessions
                    .into_iter()
                    .filter(|session| !removed_session_ids.contains(&session.id))
                    .collect::<Vec<_>>();
                drop(removed_session_ids);
                // Explicit edits apply to the resident row, never a client's
                // stale copy of unrelated fields. Validate the whole batch first.
                for update in &metadata_updates {
                    if let waku_protocol::task_metadata::TaskMetadataEdit::RewriteAutoTitle {
                        metadata_revision,
                        history_generation,
                        turn_id,
                        expected_auto_title,
                        title,
                    } = &update.edit
                    {
                        // A generated title is conditional on exactly one reviewed turn.
                        // No other edit in this batch can invalidate that precondition.
                        anyhow::ensure!(
                            agent.is_none() && metadata_updates.len() == 1,
                            "automatic title cleanup requires a standalone desktop edit"
                        );
                        let session = state
                            .sessions
                            .iter_mut()
                            .find(|s| s.id == update.session_id)
                            .ok_or_else(|| anyhow!("task no longer exists"))?;
                        anyhow::ensure!(
                            session.metadata_revision == *metadata_revision
                                && session.history_generation == *history_generation
                                && session.title == AgentSession::DEFAULT_TITLE
                                && session.auto_title == *expected_auto_title
                                && session.status == crate::model::SessionStatus::Idle
                                && session.archived_at.is_none()
                                && !session.incognito
                                && !session.boss_managed
                                && !self.boss.is_managed(session.id)
                                && self.boss.employee_including_retired(session.id).is_none(),
                            "task changed during automatic title cleanup"
                        );
                        let cleaned = waku_protocol::model::strip_injected_prompt_blocks(title);
                        anyhow::ensure!(
                            !cleaned.is_empty() && cleaned != session.display_title(),
                            "automatic title cleanup requires a new title"
                        );
                        self.task_store.hydrate(session)?;
                        anyhow::ensure!(
                            session.turns.last().is_some_and(|turn| {
                                turn.id == *turn_id
                                    && turn.status == crate::model::TurnStatus::Completed
                            }),
                            "reviewed turn is no longer the last completed turn"
                        );
                    }
                    let existing = state
                        .sessions
                        .iter()
                        .find(|s| s.id == update.session_id)
                        .ok_or_else(|| anyhow::anyhow!("task no longer exists"))?;
                    if let waku_protocol::task_metadata::TaskMetadataEdit::Workspace {
                        workspace,
                        moved_from,
                    } = &update.edit
                    {
                        anyhow::ensure!(
                            !existing.is_busy()
                                && !existing.boss_managed
                                && self.boss.employee_including_retired(existing.id).is_none(),
                            "task cannot move to a worktree while busy or managed"
                        );
                        if existing.workspace.is_local() {
                            anyhow::ensure!(
                                matches!(
                                    workspace,
                                    SessionWorkspace::Worktree {
                                        adopted_by: None,
                                        borrowed: false,
                                        ..
                                    }
                                ),
                                "move requires a new task worktree"
                            );
                            let project = state
                                .projects
                                .iter()
                                .find(|project| project.id == existing.project_id)
                                .ok_or_else(|| anyhow!("task project no longer exists"))?;
                            anyhow::ensure!(
                                moved_from.as_ref() == Some(&project.path),
                                "task checkout changed before the move"
                            );
                        } else {
                            // Branch checkout and rebase update metadata on
                            // the existing checkout, without moving the task.
                            let mut expected = existing.workspace.clone();
                            let (
                                SessionWorkspace::Worktree {
                                    branch, base_branch, ..
                                },
                                SessionWorkspace::Worktree {
                                    branch: next_branch,
                                    base_branch: next_base,
                                    ..
                                },
                            ) = (&mut expected, workspace)
                            else {
                                bail!("task is no longer in the local checkout");
                            };
                            if branch != next_branch {
                                anyhow::ensure!(
                                    match next_branch {
                                        Some(name) => !name.is_empty() && base_branch == next_base,
                                        None => !existing.has_started()
                                            && next_base.as_ref().is_some_and(|base| !base.is_empty()),
                                    },
                                    "invalid worktree branch update"
                                );
                                branch.clone_from(next_branch);
                            }
                            if base_branch != next_base {
                                anyhow::ensure!(
                                    next_base.as_ref().is_some_and(|base| !base.is_empty()),
                                    "worktree base cannot be empty"
                                );
                                base_branch.clone_from(next_base);
                            }
                            anyhow::ensure!(
                                workspace == &expected
                                    && moved_from == &existing.workspace_moved_from,
                                "worktree branch update cannot change the checkout"
                            );
                        }
                    }
                    if existing
                        .metadata_revision
                        .checked_add(metadata_updates.len() as u64)
                        .is_none_or(|revision| revision > i64::MAX as u64)
                    {
                        bail!("task metadata revision exhausted");
                    }
                    if matches!(&update.edit, waku_protocol::task_metadata::TaskMetadataEdit::Rename { title } if title.trim().is_empty())
                    {
                        bail!("task title must not be empty");
                    }
                    if matches!(
                        &update.edit,
                        waku_protocol::task_metadata::TaskMetadataEdit::Archive { .. }
                    ) && existing.boss_managed
                        && existing.planning.is_none()
                        && existing.project_id == self.boss.identity_and_session().0.id
                        && self.boss.employee_including_retired(existing.id).is_none()
                    {
                        bail!("Boss chat archival belongs to rotation");
                    }
                }
                let mut saved_ids = Vec::with_capacity(sessions.len() + metadata_updates.len());
                for mut update in metadata_updates {
                    let existing = state
                        .sessions
                        .iter_mut()
                        .find(|s| s.id == update.session_id)
                        .expect("validated task metadata target");
                    let was_archived = existing.archived_at.is_some();
                    if let waku_protocol::task_metadata::TaskMetadataEdit::Workspace {
                        moved_from,
                        ..
                    } = &mut update.edit
                    {
                        // A cold list row omits the pending move notice. Branch and
                        // base edits on an existing checkout must preserve it.
                        self.task_store.hydrate(existing)?;
                        if matches!(existing.workspace, SessionWorkspace::Worktree { .. }) {
                            moved_from.clone_from(&existing.workspace_moved_from);
                        }
                    }
                    update.edit.apply(existing);
                    existing.metadata_revision += 1;
                    existing.updated_at = existing.updated_at.max(crate::model::unix_time());
                    // A sweep is an intent to be dormant. The save's own
                    // timestamp must not immediately wake it again.
                    if let waku_protocol::task_metadata::TaskMetadataEdit::Placement {
                        dormant_at: Some(at),
                        ..
                    } = update.edit
                    {
                        existing.dormant_at = Some(at.max(existing.updated_at));
                    }
                    if !was_archived && existing.archived_at.is_some() {
                        newly_archived.push(existing.id);
                    }
                    saved_ids.push(existing.id);
                }
                for mut session in sessions {
                    let session_id = session.id;
                    if let Some(tail) = tails.remove(&session_id) {
                        splice_session_tail(&state.sessions, &mut bases, &mut session, tail);
                    }
                    // Check the catalog before borrowing its session mutably.
                    let switch_target = session
                        .workspace_move
                        .as_ref()
                        .filter(|change| {
                            change.project_switch
                                && (events.task_views_enabled()
                                    || stable_sessions.contains(&session_id))
                        })
                        .map(|change| {
                            state.projects.iter().any(|project| {
                                project.id == session.project_id
                                    && project.path == change.to
                                    && !project.temporary
                                    && !project.is_projectless()
                            })
                        });
                    let applied = if let Some(existing) = state
                        .sessions
                        .iter_mut()
                        .find(|existing| existing.id == session_id)
                    {
                        // Timestamps and event cursors cannot revive a projection
                        // from before a destructive history change. Return the
                        // canonical row; explicit metadata edits stay independent.
                        if session.detail_loaded
                            && session.history_generation != existing.history_generation
                        {
                            session = existing.clone();
                        }
                        session.work_activity = session.work_activity.max(existing.work_activity);
                        session.landed_at = existing.landed_at.or(session.landed_at);
                        let employee = self.boss.employee_including_retired(session_id);
                        if existing.project_id != session.project_id {
                            if session.metadata_revision < existing.metadata_revision {
                                continue;
                            }
                            if let Some(valid) = switch_target {
                                if valid
                                    && employee.is_none()
                                    && !existing.boss_managed
                                    && !self.boss.is_managed(session_id)
                                {
                                    self.task_store.hydrate(existing)?;
                                    if apply_project_switch(existing, &session) {
                                        saved_ids.push(session_id);
                                    }
                                }
                                continue;
                            }
                        }
                        // Boss chat archival belongs to rotation, never a client
                        // projection. Preserve both the active and retired flags.
                        if employee.is_none()
                            && existing.boss_managed
                            && existing.planning.is_none()
                            && existing.project_id == self.boss.identity_and_session().0.id
                        {
                            session.archived_at = existing.archived_at;
                        }
                        // Metadata versions are independent of streaming timestamps.
                        // A delayed transcript save cannot undo a confirmed edit.
                        use waku_protocol::task_metadata::TaskMetadata;
                        if session.metadata_revision < existing.metadata_revision {
                            let crossed_switch = session.detail_loaded
                                && super::prompt_delivery::latest_provider_switch(existing)
                                    .is_some_and(|committed| {
                                        super::prompt_delivery::latest_provider_switch(&session)
                                            != Some(committed)
                                    });
                            if session.provider != existing.provider || crossed_switch {
                                // Keep the resume state that belongs to the committed switch.
                                continue;
                            }
                        }
                        if session.metadata_revision < existing.metadata_revision {
                            // Preparation assigns a draft's first worktree using
                            // a snapshot captured before unrelated metadata edits.
                            // That assignment is still valid; a delayed draft
                            // snapshot cannot undo an already assigned worktree.
                            let assigned_workspace = (matches!(
                                existing.workspace,
                                SessionWorkspace::NewWorktree { .. }
                            ) && matches!(
                                session.workspace,
                                SessionWorkspace::Worktree { .. }
                            ))
                            .then(|| session.workspace.clone());
                            if session.workspace != existing.workspace {
                                session
                                    .workspace_moved_from
                                    .clone_from(&existing.workspace_moved_from);
                                session.workspace_move.clone_from(&existing.workspace_move);
                            }
                            TaskMetadata::capture(existing).apply(&mut session);
                            if let Some(workspace) = assigned_workspace {
                                session.workspace = workspace;
                            }
                            session.metadata_revision = existing.metadata_revision;
                            // A stale transcript checkpoint is not an intent
                            // to wake a task the user explicitly swept.
                            if existing
                                .dormant_at
                                .is_some_and(|at| at >= existing.updated_at)
                            {
                                session.updated_at = existing.updated_at;
                            }
                        } else {
                            session.metadata_revision = existing
                                .metadata_revision
                                .checked_add(u64::from(
                                    TaskMetadata::capture(existing)
                                        != TaskMetadata::capture(&session),
                                ))
                                .filter(|revision| *revision <= i64::MAX as u64)
                                .ok_or_else(|| anyhow!("task metadata revision exhausted"))?;
                        }
                        // Employee launch selection belongs to the daemon, including
                        // retired employees. Boss chats still accept human picker edits.
                        if employee.is_some() {
                            session.provider = existing.provider;
                            session.model.clone_from(&existing.model);
                            session
                                .reasoning_effort
                                .clone_from(&existing.reasoning_effort);
                        }
                        if session.detail_loaded
                            && session.provider == existing.provider
                            && (session.pending_provider_context.is_some()
                                || existing.pending_provider_context.is_some())
                            && super::prompt_delivery::has_provider_switch_handoff(existing)
                        {
                            session
                                .pending_provider_context
                                .clone_from(&existing.pending_provider_context);
                        }
                        if events.task_views_enabled()
                            && session.detail_loaded
                            && !existing.boss_managed
                            && employee.is_none()
                            && !stable_sessions.contains(&session_id)
                        {
                            self.task_store.hydrate(existing)?;
                            preserve_task_view_projection(existing, &mut session);
                        }
                        // The `boss_managed` stamp outlives document
                        // membership: a rotated-out Boss chat is in no
                        // roster and owns no pointer, yet its archival stays
                        // daemon-owned and out of a stale save's reach.
                        if employee.is_some()
                            || existing.boss_managed
                            || self.boss.is_managed(session_id)
                            || stable_sessions.contains(&session_id)
                        {
                            // A queued employee's shell is memory-only — an
                            // archive flag a client saves on it dies at
                            // restart. The roster record carries the stop
                            // once the merge lock is released.
                            let was_archived = existing.archived_at.is_some();
                            // Ordinary stable chats keep user-owned archive
                            // changes; the managed merge otherwise makes this
                            // stamp monotonic for Boss and employee sessions.
                            let archive = (stable_sessions.contains(&session_id)
                                && employee.is_none()
                                && !existing.boss_managed
                                && !self.boss.is_managed(session_id)
                                && session.updated_at >= existing.updated_at)
                                .then_some(session.archived_at);
                            merge_stale_session_metadata(existing, session);
                            if let Some(archive) = archive {
                                existing.archived_at = archive;
                            }
                            if !was_archived && existing.archived_at.is_some() {
                                newly_archived.push(session_id);
                            }
                            true
                        } else if !session.detail_loaded {
                            merge_session_list_columns(
                                existing,
                                session,
                                active_runtimes.contains_key(&session_id),
                            )
                        } else if existing.has_started() && !session.has_started() {
                            // A session that has started can never become a
                            // draft again; an "empty" loaded projection is a
                            // skeleton that lost its marker, not a cleared
                            // transcript.
                            false
                        } else if session_projection_precedes(
                            existing,
                            &session,
                            active_runtimes.get(&session_id).copied(),
                        ) {
                            merge_stale_session_metadata(existing, session);
                            true
                        } else {
                            // A daemon restart leaves catalog rows cold.
                            // Recover the durable queue before replacing detail.
                            self.task_store.hydrate(existing)?;
                            session
                                .response_fork_origin
                                .clone_from(&existing.response_fork_origin);
                            preserve_daemon_checkpoints(existing, &mut session);
                            preserve_daemon_queued_messages(existing, &mut session);
                            honor_details_pruned(existing, &mut session);
                            // Selected settings are user metadata; only the
                            // provider activation mark merges independently.
                            session.config_activation =
                                existing.config_activation.max(session.config_activation);
                            session.spawn_group_root = existing.spawn_group_root;
                            *existing = session;
                            true
                        }
                    } else if session.detail_loaded && session.has_started() {
                        // Re-registering an incognito task after a restart must
                        // preserve the client's metadata high-water as well as
                        // its transcript. A counter outside SQLite's range is invalid.
                        session.response_fork_origin = None;
                        if session.metadata_revision >= i64::MAX as u64 {
                            bail!("invalid task metadata revision");
                        }
                        if session.history_generation > i64::MAX as u64 {
                            bail!("invalid task history generation");
                        }
                        state.sessions.push(session);
                        true
                    } else {
                        // A skeleton can update a known row but never create
                        // one — none of its detail is real. An unstarted draft
                        // owns no row either: cataloguing it would project it
                        // back to every client as a phantom "New task" skeleton.
                        false
                    };
                    if applied {
                        saved_ids.push(session_id);
                    }
                }
                let used_project_ids = state
                    .sessions
                    .iter()
                    .map(|session| session.project_id)
                    .collect::<std::collections::HashSet<_>>();
                let now = crate::model::unix_time();
                state.projects.retain(|project| {
                    !project.is_projectless()
                        || used_project_ids.contains(&project.id)
                        || now.saturating_sub(project.created_at) < UNUSED_PROJECTLESS_GRACE_SECONDS
                });
                for session_id in &saved_ids {
                    state.mark_session_dirty(*session_id);
                }
                // Archiving a task deletes its side chats — the same rule the
                // native app applies. A client that only flips `archived_at`
                // must not leave them in the catalog.
                let mut cascaded = Vec::new();
                let mut queue: Vec<Uuid> = state
                    .sessions
                    .iter()
                    .filter(|session| session.archived_at.is_some())
                    .map(|session| session.id)
                    .collect();
                while let Some(parent) = queue.pop() {
                    for session in state
                        .sessions
                        .iter()
                        .filter(|session| session.side_chat_of == Some(parent))
                    {
                        cascaded.push(session.id);
                        queue.push(session.id);
                    }
                }
                let cascaded_roots = state
                    .sessions
                    .iter()
                    .filter(|session| cascaded.contains(&session.id))
                    .filter_map(|session| session.workspace.path().map(Path::to_path_buf))
                    .collect::<Vec<_>>();
                if !cascaded.is_empty() {
                    state
                        .sessions
                        .retain(|session| !cascaded.contains(&session.id));
                    let mut removed = self.removed_session_ids.lock();
                    for id in &cascaded {
                        removed.insert(*id);
                    }
                }
                // The batch claims the dirty marks up front so a session
                // re-dirtied while the write runs unlocked keeps its flag.
                let batch = self.task_store.save_batch(&mut state);
                // Acknowledge the exact revision in this durable batch, not
                // a later resident edit that might still be waiting to write.
                let metadata_reply = metadata_only.then(|| {
                    saved_ids
                        .iter()
                        .filter_map(|id| {
                            state
                                .sessions
                                .iter()
                                .find(|session| session.id == *id)
                                .map(AgentSession::list_projection)
                        })
                        .collect::<Vec<_>>()
                });
                state.unmark_sessions_dirty(&batch.dirty_ids);
                // A delayed client-save snapshot must not overwrite a newer
                // stable transcript after its host cursor has committed. Keep
                // the state lock through writes in the opt-in configuration,
                // including first admission before its link row exists.
                #[cfg(test)]
                let test_root = self.stable_test_root.as_ref();
                #[cfg(not(test))]
                let test_root = None;
                let serialized = if !stable_sessions.is_empty()
                    || crate::stable_runtime::configured(test_root)
                {
                    Some(state)
                } else {
                    drop(state);
                    None
                };
                let written = self.task_store.write_batch(&batch);
                drop(serialized);
                if let Err(error) = written {
                    // The rows never landed — the marks go back so the next
                    // save retries them.
                    let mut state = self.task_state.lock();
                    for id in &batch.dirty_ids {
                        state.mark_session_dirty(*id);
                    }
                    return Err(error.into());
                }
                self.stop_queued_employees(&newly_archived);
                let removed_terminals = self.sweep_orphaned_terminals(&cascaded, &cascaded_roots);
                drop_detached(removed_terminals);
                let removed_runtimes = cascaded
                    .iter()
                    .filter_map(|id| self.remove_runtime(*id, None, true))
                    .collect::<Vec<_>>();
                drop_detached(removed_runtimes);
                let mut state = self.task_state.lock();
                let sessions = metadata_reply.unwrap_or_else(|| {
                    saved_ids
                        .into_iter()
                        .filter_map(|id| {
                            state
                                .sessions
                                .iter()
                                .find(|session| session.id == id)
                                .cloned()
                        })
                        .collect::<Vec<_>>()
                });
                self.auto_prompts.consider(
                    &sessions
                        .iter()
                        .filter(|session| !self.boss.is_managed(session.id))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                // The save above can adopt full transcripts for every session
                // the client touched. Keep only the recent window resident;
                // the echoed clones above still carry the saved detail.
                trim_resident_transcripts(&mut state, &active_runtimes.keys().copied().collect());
                let sessions = sessions
                    .into_iter()
                    .map(|mut session| {
                        let employee = self.boss.employee(session.id);
                        project_employee_selection(&mut session, employee.as_ref());
                        session
                    })
                    .collect();
                Ok(ResponsePayload::TaskStateSaved { sessions })
            }
            Command::RemoveSession => {
                self.remove_session(session_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RemoveProject { project_id } => {
                self.remove_project(project_id)?;
                Ok(ResponsePayload::Ack)
            }
            Command::RefreshSessionHistory { windowed } => {
                use waku_protocol::provider_session::CodexHistoryRefresh;
                let baseline = loop {
                    let generation = {
                        let state = self.task_state.lock();
                        anyhow::ensure!(
                            !self.runtime_lifecycles.rewinding.lock().contains(&session_id),
                            "task is rewinding; retry the history refresh when it finishes"
                        );
                        let session = state
                            .sessions
                            .iter()
                            .find(|s| s.id == session_id)
                            .ok_or_else(|| anyhow!("the task no longer exists"))?;
                        if session.detail_loaded {
                            break CodexHistoryRefresh::capture(session);
                        }
                        session.history_generation
                    };
                    let stored = self.task_store.load_session_detail(session_id)?;
                    let mut state = self.task_state.lock();
                    anyhow::ensure!(
                        !self.runtime_lifecycles.rewinding.lock().contains(&session_id),
                        "task is rewinding; retry the history refresh when it finishes"
                    );
                    let session = state
                        .sessions
                        .iter_mut()
                        .find(|s| s.id == session_id)
                        .ok_or_else(|| anyhow!("the task no longer exists"))?;
                    if session.history_generation != generation {
                        continue;
                    }
                    if !session.detail_loaded {
                        if let Some(stored) = stored {
                            anyhow::ensure!(
                                stored.history_generation == generation,
                                "stored detail belongs to a different task history generation"
                            );
                            crate::persistence::apply_session_detail(session, stored);
                        } else {
                            session.detail_loaded = true;
                        }
                    }
                    break CodexHistoryRefresh::capture(session);
                };
                let Some(baseline) = baseline else {
                    return Ok(ResponsePayload::ProviderSessionHistory {
                        history: Default::default(),
                        resolved_cwd: None,
                    });
                };
                let binary = self.provider_binary(ProviderKind::Codex)?;
                // Read all display text for the missing suffix, including gaps
                // longer than the catalog import's 100-turn preview window.
                let history = crate::codex_session::provider_session_history(
                    &binary,
                    baseline.thread_id(),
                    usize::MAX,
                )?;
                let (current, batch) = {
                    let mut state = self.task_state.lock();
                    let session = state.sessions.iter_mut().find(|s| s.id == session_id);
                    let current = !self.runtime_lifecycles.rewinding.lock().contains(&session_id)
                        && session
                            .as_ref()
                            .is_some_and(|session| baseline.still_current(session));
                    // Apply the provider suffix only to the history it was read for.
                    let batch = if current
                        && (windowed || events.task_views_enabled())
                        && let Some(session) = session
                        && waku_protocol::provider_session::append_codex_history(session, &history)
                    {
                        state.mark_session_dirty(session_id);
                        let batch = self.task_store.transcript_read_batch(&mut state, session_id);
                        if let Some(batch) = &batch {
                            state.unmark_sessions_dirty(&batch.dirty_ids);
                        }
                        batch
                    } else {
                        None
                    };
                    (current, batch)
                };
                if let Some(batch) = batch {
                    self.write_transcript_read_batch(&batch)?;
                    if windowed {
                        return Ok(ResponsePayload::Ack);
                    }
                }
                // Legacy clients keep their existing merge-and-save contract.
                Ok(ResponsePayload::ProviderSessionHistory {
                    history: if current && !windowed {
                        history
                    } else {
                        Default::default()
                    },
                    resolved_cwd: None,
                })
            }
            Command::CheckLostTurnRecovery => Ok(ResponsePayload::Ack),
            Command::StopLostTurn {
                turn_id,
                history_generation,
                metadata_revision,
            } => {
                anyhow::ensure!(agent.is_none(), "task Stop requires user authority");
                self.stop_lost_turn(session_id, turn_id, history_generation, metadata_revision)
            }
            Command::SettleLostTurn {
                turn_id,
                history_generation,
                metadata_revision,
                resume_planned,
            } => {
                anyhow::ensure!(agent.is_none(), "task recovery requires user authority");
                self.settle_lost_turn(
                    session_id,
                    turn_id,
                    history_generation,
                    metadata_revision,
                    resume_planned,
                )
            }
            Command::HydrateSession { session_id } => {
                // The skeleton leaves the global lock for the SQLite read and
                // JSON parse — `load_session_detail` opens its own connection,
                // so it cannot queue behind a save holding `task_state` or
                // `storage` for its whole write. The lock is retaken only to
                // merge the detail back and trim the resident window.
                let mut session = {
                    let state = self.task_state.lock();
                    let Some(session) = state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .cloned()
                    else {
                        return Ok(ResponsePayload::Session { session: None });
                    };
                    session
                };
                if !session.detail_loaded {
                    match self.task_store.load_session_detail(session_id)? {
                        Some(detail) => {
                            crate::persistence::apply_session_detail(&mut session, detail);
                        }
                        // A session with no stored row is already whole.
                        None => session.detail_loaded = true,
                    }
                }
                // Live runtimes stay resident; everything else is trimmed to
                // the recency window once the response is built.
                let pinned = self.sessions.lock().keys().copied().collect();
                let mut state = self.task_state.lock();
                let session = match state
                    .sessions
                    .iter_mut()
                    .find(|existing| existing.id == session_id)
                {
                    Some(existing) => {
                        // A racing hydration may have landed meanwhile;
                        // applying the same stored detail again is harmless,
                        // but overwriting a session that gained newer unsaved
                        // detail is not.
                        if !existing.detail_loaded && session.detail_loaded {
                            crate::persistence::apply_session_detail(existing, session);
                        }
                        Some(existing.clone())
                    }
                    // Removed while the read ran — still answer with what was
                    // stored; the client drops sessions it no longer has.
                    None => Some(session),
                };
                trim_resident_transcripts(&mut state, &pinned);
                let session = session.map(|mut session| {
                    let employee = self.boss.employee(session.id);
                    project_employee_selection(&mut session, employee.as_ref());
                    session
                });
                Ok(ResponsePayload::Session { session })
            }
            Command::ReadTranscriptWindow { request } => {
                let window = self.read_transcript_window(request)?;
                Ok(ResponsePayload::TranscriptWindow { window })
            }
            Command::ReadTranscriptPayload { request } => {
                let payload = self.read_transcript_payload(request)?;
                Ok(ResponsePayload::TranscriptPayload { payload })
            }
            Command::FindTranscript { request } => {
                let result = self.find_transcript(request)?;
                Ok(ResponsePayload::TranscriptFind { result })
            }
            Command::SwitchSessionProvider { request } => {
                anyhow::ensure!(agent.is_none(), "provider switches require user authority");
                let session = self.switch_session_provider(session_id, request, &events)?;
                Ok(ResponsePayload::Session {
                    session: Some(session),
                })
            }
            Command::IndexSession => Ok(ResponsePayload::Ack),
            Command::SearchSessionMessages {
                query,
                limit,
                scope,
                session_ids,
            } => {
                let matches = self.search_session_messages(
                    &query,
                    limit,
                    scope,
                    None,
                    None,
                    session_ids.as_deref(),
                )?;
                Ok(ResponsePayload::SessionMessageMatches { matches })
            }
            Command::ListProviderSessions { provider, limit } => {
                const MAX_PROVIDER_SESSIONS: usize = 500;
                let limit = limit.min(MAX_PROVIDER_SESSIONS);
                if limit == 0 {
                    return Ok(ResponsePayload::ProviderSessions {
                        sessions: Vec::new(),
                        status: Default::default(),
                    });
                }
                ensure_shell_environment();
                let settings = self.settings.get();
                if settings.disabled_providers.contains(&provider) {
                    return Ok(ResponsePayload::ProviderSessions {
                        sessions: Vec::new(),
                        status: Default::default(),
                    });
                }
                let binary_override = settings
                    .provider_binary_overrides
                    .get(&provider)
                    .map(String::as_str);
                let Some(binary) = crate::model::provider_probe(provider, binary_override).path
                else {
                    return Ok(ResponsePayload::ProviderSessions {
                        sessions: Vec::new(),
                        status: ProviderSessionCatalogStatus::BinaryMissing,
                    });
                };
                // Discovery is deliberately provider-scoped. Opening Resume
                // must not start every installed agent CLI, and another
                // provider is queried only after the user explicitly picks it.
                let mut catalog: crate::acp_session::ProviderSessionCatalog = match provider {
                    // Antigravity conversations live in its own TUI; there is
                    // no Goddard transcript to import.
                    ProviderKind::Antigravity => {
                        crate::acp_session::ProviderSessionCatalog::unsupported()
                    }
                    ProviderKind::Amp => {
                        crate::amp_session::list_provider_sessions(&binary, limit)?.into()
                    }
                    ProviderKind::Claude => {
                        crate::claude_session::list_provider_sessions(limit)?.into()
                    }
                    ProviderKind::Codex => {
                        crate::codex_session::list_provider_sessions(&binary, limit)?.into()
                    }
                    ProviderKind::Copilot => {
                        crate::copilot_session::list_provider_sessions(limit)?.into()
                    }
                    ProviderKind::Cursor
                    | ProviderKind::Devin
                    | ProviderKind::Fx
                    | ProviderKind::Droid
                    | ProviderKind::Goose => {
                        crate::acp_session::list_provider_sessions(provider, &binary, &[], limit)?
                    }
                    ProviderKind::OpenCode => {
                        crate::opencode_session::list_provider_sessions(&binary, limit)?.into()
                    }

                    ProviderKind::DeepSeek => {
                        crate::deepseek_session::list_provider_sessions(&binary, limit)?.into()
                    }
                    ProviderKind::Grok => {
                        crate::grok_session::list_provider_sessions(limit)?.into()
                    }
                    ProviderKind::Kimi => {
                        crate::kimi_session::list_provider_sessions(limit)?.into()
                    }
                    ProviderKind::Muse => {
                        crate::muse_session::list_provider_sessions(&binary, limit)?.into()
                    }
                    ProviderKind::OhMyPi | ProviderKind::Pi => {
                        crate::pi_session::list_provider_sessions(provider, limit)?.into()
                    }
                };
                catalog.sessions.sort_by(|a, b| {
                    b.updated_at
                        .cmp(&a.updated_at)
                        .then_with(|| a.title.cmp(&b.title))
                });
                let imported = {
                    let state = self.task_state.lock();
                    state
                        .sessions
                        .iter()
                        .filter_map(|session| session.provider_cursor.as_ref())
                        .map(|cursor| (cursor.provider(), cursor.native_id().to_owned()))
                        .collect::<HashSet<_>>()
                };
                catalog.sessions.retain(|session| {
                    !imported.contains(&(session.provider(), session.cursor.native_id().to_owned()))
                });
                catalog.sessions.truncate(limit);
                for session in &mut catalog.sessions {
                    session.cwd_missing = !session.cwd.is_dir();
                }
                Ok(ResponsePayload::ProviderSessions {
                    sessions: catalog.sessions,
                    status: catalog.status,
                })
            }
            Command::LoadProviderSession {
                cursor,
                cwd,
                updated_at,
            } => {
                // Preserve every native turn shell for exact provider turn
                // numbering, but bound imported display text to recent turns.
                const VISIBLE_TURN_LIMIT: usize = 100;
                // A `cwd_missing` session's recorded folder is gone; launch
                // and load in the nearest surviving ancestor instead.
                let cwd = crate::acp_session::resume_working_directory(&cwd);
                let history = match &cursor {
                    ProviderResumeCursor::Amp { thread_id, .. } => {
                        let binary = self.provider_binary(ProviderKind::Amp)?;
                        crate::amp_session::provider_session_history(
                            &binary,
                            &cwd,
                            thread_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::Claude { session_id, .. } => {
                        self.provider_binary(ProviderKind::Claude)?;
                        crate::claude_session::provider_session_history(
                            session_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::Codex { thread_id } => {
                        let binary = self.provider_binary(ProviderKind::Codex)?;
                        crate::codex_session::provider_session_history(
                            &binary,
                            thread_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::Copilot { session_id } => {
                        crate::copilot_session::provider_session_history(
                            session_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    // OpenCode is not an ACP provider: its history comes from
                    // the adopted background service's own export route.
                    ProviderResumeCursor::OpenCode { session_id, .. } => {
                        let binary = self.provider_binary(ProviderKind::OpenCode)?;
                        crate::opencode_session::provider_session_history(
                            &binary,
                            session_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::Cursor { session_id, .. }
                    | ProviderResumeCursor::Devin { session_id }
                    | ProviderResumeCursor::Fx { session_id }
                    | ProviderResumeCursor::Goose { session_id }
                    | ProviderResumeCursor::Grok { session_id }
                    | ProviderResumeCursor::Kimi { session_id }
                    | ProviderResumeCursor::Droid { session_id } => {
                        let provider = cursor.provider();
                        let binary = self.provider_binary(provider)?;
                        crate::acp_session::provider_session_history(
                            provider,
                            &binary,
                            &cwd,
                            session_id,
                            VISIBLE_TURN_LIMIT,
                            updated_at,
                        )?
                    }
                    ProviderResumeCursor::Muse { session_id, .. } => {
                        let binary = self.provider_binary(ProviderKind::Muse)?;
                        crate::muse_session::provider_session_history(
                            &binary,
                            session_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::DeepSeek { session_id } => {
                        let binary = self.provider_binary(ProviderKind::DeepSeek)?;
                        crate::deepseek_session::provider_session_history(
                            &binary,
                            session_id,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::OhMyPi {
                        session_id,
                        session_file,
                    }
                    | ProviderResumeCursor::Pi {
                        session_id,
                        session_file,
                    } => {
                        self.provider_binary(cursor.provider())?;
                        let session_file = session_file.as_deref().ok_or_else(|| {
                            anyhow!(
                                "{} did not report its native session file",
                                cursor.provider().display_name()
                            )
                        })?;
                        crate::pi_session::provider_session_history(
                            cursor.provider(),
                            session_id,
                            session_file,
                            VISIBLE_TURN_LIMIT,
                        )?
                    }
                    ProviderResumeCursor::Antigravity { .. } => {
                        bail!(
                            "Antigravity conversations live in its own TUI; there is no transcript to import"
                        )
                    }
                };
                Ok(ResponsePayload::ProviderSessionHistory {
                    history,
                    resolved_cwd: Some(cwd),
                })
            }
            Command::LoadComposerDrafts => {
                if !self.settings.get().composer_drafts_experiment_enabled {
                    anyhow::bail!("composer drafts experiment is disabled");
                }
                Ok(ResponsePayload::ComposerDrafts {
                    drafts: self.composer_drafts.load()?,
                })
            }
            Command::SaveComposerDrafts { drafts, generation } => {
                if !self.settings.get().composer_drafts_experiment_enabled {
                    anyhow::bail!("composer drafts experiment is disabled");
                }
                self.composer_drafts.save(drafts, generation)?;
                Ok(ResponsePayload::Ack)
            }
            Command::ApplyComposerDraftChanges { changes } => {
                if !self.settings.get().composer_drafts_experiment_enabled {
                    anyhow::bail!("composer drafts experiment is disabled");
                }
                self.composer_drafts.apply_changes(changes)?;
                Ok(ResponsePayload::Ack)
            }
            Command::StoreBlob { mime_type, bytes } => {
                let reference = self
                    .task_store
                    .blobs()
                    .store_image_bytes(&mime_type, &bytes)?;
                let path = self
                    .task_store
                    .blobs()
                    .path_for(&reference)
                    .ok_or_else(|| anyhow!("stored blob has no daemon path"))?;
                Ok(ResponsePayload::BlobStored { reference, path })
            }
            Command::ImportAttachment { name, upload } => Ok(ResponsePayload::AttachmentStored {
                attachment: self.attachments.import(&name, upload)?,
            }),
            Command::ImportPathAttachment { path } => Ok(ResponsePayload::AttachmentStored {
                attachment: self.attachments.import_path(&path)?,
            }),
            Command::ReadBlob { reference } => {
                let path = self
                    .task_store
                    .blobs()
                    .path_for(&reference)
                    .ok_or_else(|| anyhow!("invalid blob reference"))?;
                Ok(ResponsePayload::BlobData {
                    bytes: std::fs::read(path)?,
                })
            }
            Command::ReadAttachment { reference, path } => Ok(ResponsePayload::BlobData {
                bytes: self.attachments.read_file(&reference, &path)?,
            }),
            Command::SweepBlobs => {
                self.task_store.blob_sweep()();
                Ok(ResponsePayload::Ack)
            }
            Command::ForkSessionFromResponse { turn_count } => {
                let (session, checkpoint_warning) =
                    self.fork_session_from_response(session_id, turn_count, None)?;
                Ok(ResponsePayload::SessionForked {
                    session,
                    checkpoint_warning,
                })
            }
            Command::ForkSessionFromResponseChecked {
                turn_count,
                turn_id,
                tip_turn_id,
                history_generation,
                metadata_revision,
                provider,
                provider_cursor,
                project_id,
                workspace,
                cwd,
                operation_id,
            } => {
                let expected = super::response_ops::ForkExpectation {
                    turn_id,
                    tip_turn_id,
                    history_generation,
                    metadata_revision,
                    provider,
                    provider_cursor,
                    project_id,
                    workspace,
                    cwd,
                    operation_id,
                };
                let (session, checkpoint_warning) =
                    self.fork_session_from_response(session_id, turn_count, Some(expected))?;
                Ok(ResponsePayload::SessionForked {
                    session,
                    checkpoint_warning,
                })
            }
            Command::FindResponseFork { operation_id } => {
                let found = self.find_response_fork(session_id, operation_id)?;
                let session = found.and_then(|id| {
                    self.task_state
                        .lock()
                        .sessions
                        .iter()
                        .find(|task| task.id == id)
                        .map(AgentSession::list_projection)
                });
                Ok(ResponsePayload::ResponseForkFound { session })
            }
            Command::RewindSessionToMessage { turn_count } => {
                let (session, cleanup_warning) = self.rewind_session_to_message(
                    session_id,
                    turn_count,
                    None,
                    runtime_id,
                    cancellation,
                )?;
                Ok(ResponsePayload::SessionRewound {
                    session,
                    cleanup_warning,
                })
            }
            Command::RewindSessionToMessageChecked {
                turn_count,
                turn_id,
                tip_turn_id,
                history_generation,
                metadata_revision,
                provider,
                cwd,
                message,
            } => {
                let (session, cleanup_warning) = self.rewind_session_to_message(
                    session_id,
                    turn_count,
                    Some(super::response_ops::RewindExpectation {
                        turn_id,
                        tip_turn_id,
                        history_generation,
                        metadata_revision,
                        provider,
                        cwd,
                        message: *message,
                    }),
                    runtime_id,
                    cancellation,
                )?;
                Ok(ResponsePayload::SessionRewound {
                    session,
                    cleanup_warning,
                })
            }
            Command::ForkProviderSession { request } => {
                Ok(ResponsePayload::ProviderSessionForked {
                    result: fork_provider_session(request)?,
                })
            }
            Command::Workspace {
                operation:
                    WorkspaceOperation::RecoverTaskWorkspace {
                        session_id,
                        path,
                        restore,
                    },
            } => Ok(ResponsePayload::Workspace {
                result: WorkspaceResult::TaskWorkspace {
                    workspace: self.recover_task_workspace(session_id, path, restore)?,
                },
            }),
            Command::Workspace {
                operation: WorkspaceOperation::InspectTaskScratch { session_id },
            } => Ok(ResponsePayload::Workspace {
                result: self.inspect_task_scratch(session_id),
            }),
            Command::Workspace {
                operation: WorkspaceOperation::ReclaimTaskScratch { session_id },
            } => Ok(ResponsePayload::Workspace {
                result: self.reclaim_task_scratch(session_id),
            }),
            Command::Workspace {
                operation: WorkspaceOperation::InspectCheckoutStatus { cwd, base },
            } => Ok(ResponsePayload::Workspace {
                result: WorkspaceResult::CheckoutStatus {
                    status: self.checkout_history.inspect(&cwd, base.as_deref())?,
                },
            }),
            Command::Workspace {
                operation:
                    WorkspaceOperation::CaptureTurnStart {
                        cwd,
                        session_id,
                        turn_count,
                        history_generation,
                    },
            } => {
                self.capture_turn_start_checkpoint(
                    cwd,
                    session_id,
                    turn_count,
                    history_generation,
                )?;
                Ok(ResponsePayload::Workspace {
                    result: WorkspaceResult::Ack,
                })
            }
            Command::Workspace {
                operation:
                    WorkspaceOperation::CaptureTurn {
                        cwd,
                        session_id,
                        turn_count,
                        untouched,
                        identity,
                    },
            } => Ok(ResponsePayload::Workspace {
                result: WorkspaceResult::Checkpoint {
                    checkpoint: self.capture_turn_checkpoint(
                        cwd, session_id, turn_count, untouched, identity,
                    )?,
                },
            }),
            Command::Workspace {
                operation:
                    WorkspaceOperation::StartLanding {
                        id,
                        cwd,
                        base,
                        strategy,
                    },
            } => {
                let task = (!session_id.is_nil()).then_some(session_id);
                let workspace = cwd.clone();
                let target = base.clone();
                let share = self.share.clone();
                let task_state = self.task_state.clone();
                let task_store = self.task_store.clone();
                let notifier = self.task_notifier.lock().clone();
                // Admission returns before execution; queued/running Git work
                // must still keep the daemon's idle-shutdown gate occupied.
                let admission = self.idle_shutdown.enter()?;
                let job = waku_git::landing_queue::enqueue(
                    &cwd,
                    id,
                    task,
                    waku_protocol::landing::LandingKind::Land,
                    base.as_deref(),
                    strategy,
                    move |permit| {
                        let _admission = admission;
                        let outcome = waku_git::git_panel::land_with_permit(
                            &workspace,
                            target.as_deref(),
                            strategy,
                            permit,
                        )?;
                        if catalog_ops::record_land_outcome(
                            &task_state,
                            &task_store,
                            task,
                            &workspace,
                            &outcome,
                        ) && let Some(notifier) = notifier
                        {
                            notifier();
                        }
                        share.note_repo_activity();
                        Ok(waku_protocol::landing::LandingResult::Land { outcome })
                    },
                )?;
                let sink = events.clone();
                waku_git::landing_queue::observe(
                    job.queue_id,
                    events.source_subscriber_id(),
                    Arc::new(move |queue, revision| sink.landing_queue_changed(queue, revision)),
                )?;
                Ok(ResponsePayload::Workspace {
                    result: WorkspaceResult::LandingJob {
                        job: waku_git::landing_queue::job(job.id)?,
                    },
                })
            }
            Command::Workspace { operation } => {
                let landing_workspace = match &operation {
                    WorkspaceOperation::Land { cwd, .. } => Some(cwd.clone()),
                    _ => None,
                };
                // Commit/push/land move local refs — prompt the share
                // poll so synced branches push and notify promptly
                // rather than waiting out the interval.
                let kick = matches!(
                    operation,
                    WorkspaceOperation::Commit { .. }
                        | WorkspaceOperation::Push { .. }
                        | WorkspaceOperation::PushBase { .. }
                        | WorkspaceOperation::Land { .. }
                        | WorkspaceOperation::RebaseOnto { .. }
                );
                let review_move = match &operation {
                    WorkspaceOperation::ReviewApprove { cwd, .. } => {
                        Some((cwd.clone(), ReviewMove::Approved))
                    }
                    WorkspaceOperation::ReviewReject { cwd, .. } => {
                        Some((cwd.clone(), ReviewMove::Rejected))
                    }
                    WorkspaceOperation::ReviewPromote { cwd } => {
                        Some((cwd.clone(), ReviewMove::Promoted))
                    }
                    _ => None,
                };
                // Only the Review* operations read the QA branch — resolve
                // it against the repository `cwd` belongs to so a project
                // override retargets its whole review train.
                let qa_branch = match &operation {
                    WorkspaceOperation::ReviewQueue { cwd }
                    | WorkspaceOperation::ReviewApprove { cwd, .. }
                    | WorkspaceOperation::ReviewReject { cwd, .. }
                    | WorkspaceOperation::ReviewPromote { cwd } => self.project_qa_branch(cwd),
                    _ => self.settings.get().qa_branch,
                };
                let mut result = crate::workspace::execute(operation, &qa_branch)?;
                if let Some(workspace) = landing_workspace
                    && let WorkspaceResult::Land { outcome } = &result
                    && catalog_ops::record_land_outcome(
                        &self.task_state,
                        &self.task_store,
                        (!session_id.is_nil()).then_some(session_id),
                        &workspace,
                        outcome,
                    )
                {
                    self.notify_task_state();
                }
                let queue = match &result {
                    WorkspaceResult::LandingJob { job: Some(job) } => Some(job.queue_id),
                    WorkspaceResult::LandingQueue { snapshot } => Some(snapshot.queue_id),
                    _ => None,
                };
                if let Some(queue) = queue {
                    let sink = events.clone();
                    waku_git::landing_queue::observe(
                        queue,
                        events.source_subscriber_id(),
                        Arc::new(move |queue, revision| {
                            sink.landing_queue_changed(queue, revision)
                        }),
                    )?;
                    result = match result {
                        WorkspaceResult::LandingQueue { .. } => WorkspaceResult::LandingQueue {
                            snapshot: waku_git::landing_queue::snapshot(queue)?,
                        },
                        WorkspaceResult::LandingJob { job: Some(job) } => {
                            WorkspaceResult::LandingJob {
                                job: waku_git::landing_queue::job(job.id)?,
                            }
                        }
                        other => other,
                    };
                }
                if kick {
                    self.share.note_repo_activity();
                }
                if let Some((cwd, review_move)) = review_move {
                    self.notify_review_moved(&cwd, review_move, &result);
                }
                Ok(ResponsePayload::Workspace { result })
            }
            command @ (Command::OpenTerminal { .. } | Command::OpenCommandTerminal { .. }) => {
                let (cwd, cols, rows, owner, command) = match command {
                    Command::OpenTerminal {
                        cwd,
                        cols,
                        rows,
                        owner,
                    } => (cwd, cols, rows, owner, None),
                    Command::OpenCommandTerminal {
                        cwd,
                        cols,
                        rows,
                        owner,
                        command,
                    } => (cwd, cols, rows, owner, Some(command)),
                    _ => unreachable!(),
                };
                // Claim before spawning so the shell's startup output can
                // never broadcast to subscribers that didn't open it.
                events.claim_terminal_channel(Vec::new());
                match self.open_terminal(&cwd, cols, rows, events.clone(), command.as_ref()) {
                    Ok(terminal) => {
                        let previous = self.terminals.lock().insert(
                            session_id,
                            TerminalEntry {
                                runtime_id,
                                owner,
                                cwd,
                                terminal,
                            },
                        );
                        drop_detached(previous);
                        Ok(ResponsePayload::Ack)
                    }
                    Err(error) => {
                        events.release_terminal_channel(session_id);
                        Err(error)
                    }
                }
            }
            Command::WriteTerminal { data } => {
                let terminals = self.terminals.lock();
                let entry = terminals
                    .get(&session_id)
                    .ok_or_else(|| anyhow!("daemon terminal {session_id} is not running"))?;
                if entry.runtime_id != runtime_id {
                    bail!(
                        "daemon terminal {session_id} belongs to runtime {}, not {runtime_id}",
                        entry.runtime_id
                    );
                }
                if events.terminal_channel_owner(session_id) != Some(events.source_subscriber_id())
                {
                    entry.terminal.claim_output(&events);
                }
                entry.terminal.write(data)?;
                Ok(ResponsePayload::Ack)
            }
            Command::ResizeTerminal { cols, rows } => {
                let terminals = self.terminals.lock();
                let entry = terminals
                    .get(&session_id)
                    .ok_or_else(|| anyhow!("daemon terminal {session_id} is not running"))?;
                if entry.runtime_id != runtime_id {
                    bail!(
                        "daemon terminal {session_id} belongs to runtime {}, not {runtime_id}",
                        entry.runtime_id
                    );
                }
                if events.terminal_channel_owner(session_id) != Some(events.source_subscriber_id())
                {
                    entry.terminal.claim_output(&events);
                }
                entry.terminal.resize(cols, rows);
                Ok(ResponsePayload::Ack)
            }
            Command::CloseTerminal => {
                let removed = {
                    let mut terminals = self.terminals.lock();
                    if let Some(entry) = terminals.get(&session_id)
                        && entry.runtime_id != runtime_id
                    {
                        bail!(
                            "daemon terminal {session_id} belongs to runtime {}, not {runtime_id}",
                            entry.runtime_id
                        );
                    }
                    terminals.remove(&session_id)
                };
                events.release_terminal_channel(session_id);
                drop_detached(removed.map(|entry| entry.terminal));
                Ok(ResponsePayload::Ack)
            }
            Command::Start { options } | Command::StartIfAbsent { options } => {
                // A guarded start is automatic recovery, not a human
                // acknowledgement of a memory-pressure pause.
                if agent.is_none() && !only_if_absent {
                    self.memory_guard.user_resume(session_id)?;
                }
                if only_if_absent {
                    anyhow::ensure!(
                        !self.agent.user_stopped(session_id),
                        "the task was stopped by the user"
                    );
                }
                let provider = decode_enum(&options.provider)?;
                let options = DriverStartOptions {
                    binary: options.binary,
                    cwd: options.cwd,
                    mode: decode_enum(&options.mode)?,
                    model: options.model,
                    reasoning_effort: options.reasoning_effort,
                    service_tier: options.service_tier,
                    context_window: options.context_window,
                    agent_preset: options.agent_preset,
                    computer_use_enabled: options.computer_use_enabled,
                    agent: None,
                    read_own_transcript: options.read_own_transcript,
                    subagents: None,
                    // Filled in by `spawn_runtime` — the daemon owns the
                    // catalog, never the wire.
                    computer_use_runtime: None,
                    mcp_servers: Vec::new(),
                    http_mcp_capability_recorder: None,
                    provider_cursor: options
                        .provider_cursor
                        .map(serde_json::from_value)
                        .transpose()
                        .context("daemon received an invalid provider cursor")?,
                    eval: None,
                    sandbox: None,
                    allow_model_fallback: false,
                    ephemeral: false,
                };
                let (handle, _) = self.spawn_runtime(
                    session_id,
                    runtime_id,
                    provider,
                    options,
                    events,
                    only_if_absent,
                )?;
                let supports_steer = handle.supports_steer();
                let supports_user_input_actions = handle.supports_user_input_actions();
                Ok(ResponsePayload::Started {
                    supports_steer,
                    supports_user_input_actions,
                })
            }
            Command::CloseSession => {
                let lifecycle = self.runtime_lifecycles.session(session_id);
                let _owner = lifecycle.lock();
                let expected = (!runtime_id.is_nil()).then_some(runtime_id);
                let current = self
                    .sessions
                    .lock()
                    .get(&session_id)
                    .map(|entry| entry.runtime_id);
                if current.is_none() || expected.is_none_or(|id| Some(id) == current) {
                    // A handoff releases the lifecycle gate while it talks to
                    // the provider. Do not shut that provider down underneath
                    // it; callers can retry close once delivery has settled.
                    let _state = self.task_state.lock();
                    anyhow::ensure!(
                        !self
                            .runtime_lifecycles
                            .prompt_drains
                            .lock()
                            .contains_key(&session_id),
                        "a prompt is being delivered; retry closing the task"
                    );
                    anyhow::ensure!(
                        !self
                            .runtime_lifecycles
                            .starting_tasks
                            .lock()
                            .contains(&session_id),
                        "task runtime is starting; retry closing the task"
                    );
                }
                let removed = self.remove_runtime(session_id, expected, false);
                if let Some(entry) = &removed {
                    let sink = events.for_session(session_id, entry.runtime_id);
                    sink.notify_runtime_ended();
                    sink.end_session_runtime();
                }
                drop_detached(removed);
                Ok(ResponsePayload::Ack)
            }
            Command::AgentCreateSession {
                provider,
                model,
                project,
                workspace,
                base_branch,
                prompt,
                title,
                reasoning_effort,
                service_tier,
                context_window,
            } => {
                // A scoped credential names its owning session; a master-token
                // request may attribute the prompt to `request.session_id`
                // when it is a known task.
                let sender = agent.or_else(|| {
                    (!session_id.is_nil() && self.known_session(session_id)).then_some(session_id)
                });
                self.agent_create_session(
                    sender,
                    AgentCreateSelection {
                        provider,
                        model,
                        title,
                        reasoning_effort,
                        service_tier,
                        context_window,
                    },
                    project,
                    workspace,
                    base_branch,
                    prompt,
                    events,
                )
            }
            Command::AgentPrompt {
                task_id,
                thread_id,
                provider,
                prompt,
                delivery,
            } => {
                let sender = agent.or_else(|| {
                    (!session_id.is_nil() && self.known_session(session_id)).then_some(session_id)
                });
                self.agent_prompt(
                    sender, task_id, thread_id, provider, prompt, delivery, events,
                )
            }
            Command::AgentWireframe { path } => self.agent_wireframe(agent, &path, &events),
            Command::WireframeComments {
                path,
                document,
                revision,
                operation,
            } => {
                let changed = !matches!(
                    operation,
                    waku_protocol::wireframe_comments::WireframeCommentOperation::List { .. }
                        | waku_protocol::wireframe_comments::WireframeCommentOperation::Get { .. }
                );
                let response = self.wireframe_comments(
                    agent,
                    session_id,
                    &path,
                    document.as_deref(),
                    revision.as_deref(),
                    operation,
                )?;
                if changed {
                    if let ResponsePayload::WireframeComments { page } = &response {
                        events.wireframe_comments_changed(
                            agent.unwrap_or(session_id),
                            page.document.clone(),
                        );
                    }
                }
                Ok(response)
            }
            Command::AgentRenameSelf { title } => self.agent_rename_self(agent, &title, &events),
            Command::AgentScratch { operation } => self.agent_scratch(agent, session_id, operation),
            Command::AgentProposeArchive { task_ids, reason } => {
                self.agent_propose_archive(agent, task_ids, reason, &events)
            }
            Command::ListSubmittedCommits => {
                anyhow::ensure!(
                    agent.is_none(),
                    "submission history requires a human client"
                );
                self.list_submitted_commits()
            }
            Command::AgentMergeSubmit => {
                // Merge submission is employee integration work — the
                // coordinator's own unit is the Boss document.
                if agent.is_some_and(|id| self.boss.is_boss_principal(id)) {
                    bail!("the boss delegates merge submission to its assigned employee");
                }
                self.agent_merge_submit(agent)
            }
            Command::InspectMergeSubmitBackup { project_id } => {
                anyhow::ensure!(agent.is_none(), "backup settings require user authority");
                let (project, qa_branch) = self.merge_submit_backup_project(project_id)?;
                Ok(ResponsePayload::MergeSubmitBackupProject {
                    project: self.merge_submit_backups.inspect(
                        project_id,
                        &project.path,
                        qa_branch,
                    )?,
                })
            }
            Command::ConfigureMergeSubmitBackup { project_id, target } => {
                anyhow::ensure!(agent.is_none(), "backup settings require user authority");
                let (project, qa_branch) = self.merge_submit_backup_project(project_id)?;
                self.merge_submit_backups.configure(
                    project_id,
                    &project.path,
                    &qa_branch,
                    target,
                )?;
                Ok(ResponsePayload::Ack)
            }
            Command::RetryMergeSubmitBackup { project_id } => {
                anyhow::ensure!(agent.is_none(), "backup retry requires user authority");
                let (project, qa_branch) = self.merge_submit_backup_project(project_id)?;
                anyhow::ensure!(
                    project.submissions_enabled,
                    "Merge Submit is disabled for this project"
                );
                let (sha, backup) =
                    self.merge_submit_backups
                        .retry(project_id, &project.path, &qa_branch)?;
                Ok(ResponsePayload::MergeSubmitBackupRetried { sha, backup })
            }
            Command::AgentReadSession {
                task_id,
                thread_id,
                provider,
                turn,
            } => self.agent_read_session(agent, task_id, thread_id, provider, turn),
            Command::AgentSearchSessions { query, last_turns } => {
                self.agent_search_sessions(agent, session_id, &query, last_turns)
            }
            Command::AgentHistorySearch {
                query,
                project,
                person,
                after,
                before,
                kind,
                limit,
                offset,
            } => self.agent_history_search(
                agent,
                session_id,
                &query,
                project.as_deref(),
                person.as_deref(),
                after.as_deref(),
                before.as_deref(),
                kind,
                limit,
                offset,
            ),
            Command::AgentProjectMap {
                query,
                path,
                max_tokens,
                intent,
                anchors,
                known_paths,
            } => {
                // Codebase research is delegation work — planning sessions
                // keep it because research is their assignment.
                if agent.is_some_and(|id| self.boss.is_boss(id)) {
                    bail!("the boss delegates codebase research to employees");
                }
                self.agent_project_map(
                    agent,
                    &query,
                    path.as_deref(),
                    max_tokens,
                    intent,
                    &anchors,
                    &known_paths,
                )
            }
            Command::AgentAsk { questions } => {
                self.agent_ask(session_id, agent, questions, &events)
            }
            Command::AgentComputerUse {
                code,
                timeout_ms,
                title,
            } => {
                if agent.is_some_and(|id| self.boss.is_boss_principal(id)) {
                    bail!("the boss delegates computer use to granted employees");
                }
                self.agent_computer_use(
                    session_id,
                    agent,
                    Some(&code),
                    timeout_ms,
                    title.as_deref(),
                )
            }
            Command::AgentComputerUseRun { request } => {
                if agent.is_some_and(|id| self.boss.is_boss_principal(id)) {
                    bail!("the boss delegates computer use to granted employees");
                }
                self.agent_computer_use_run(session_id, agent, request)
            }
            Command::AgentComputerUseReset => {
                if agent.is_some_and(|id| self.boss.is_boss_principal(id)) {
                    bail!("the boss delegates computer use to granted employees");
                }
                self.agent_computer_use(session_id, agent, None, None, None)
            }
            Command::AgentResources { operation } => {
                let owner =
                    agent.context("resource reservations require a scoped task credential")?;
                // Admission tickets and lease re-anchoring are daemon-owned —
                // the summon queue and the stable-runtime lease transfer own
                // them, not task-scoped callers.
                if matches!(
                    operation,
                    waku_protocol::resources::ResourceOperation::Admission { .. }
                        | waku_protocol::resources::ResourceOperation::Reanchor { .. }
                ) {
                    bail!("admission reservations are daemon-internal");
                }
                // An acquire can park its caller in a wait for minutes; the
                // human-facing boss delegates waits to employees instead.
                if self.boss.is_boss_principal(owner)
                    && matches!(
                        operation,
                        waku_protocol::resources::ResourceOperation::Acquire { .. }
                    )
                {
                    bail!(
                        "the boss stays available to the human — summon an employee to run workloads that reserve host resources"
                    );
                }
                use waku_protocol::resources::ResourceOperation;
                let acquiring = matches!(operation, ResourceOperation::Acquire { .. });
                let turn = match operation {
                    ResourceOperation::Acquire { .. }
                    | ResourceOperation::Attach { .. }
                    | ResourceOperation::Finish { .. } => self.agent.resource_turn(owner)?,
                    _ => None,
                };
                let broker = self.resource_broker()?;
                let status = broker.operate_for_turn(owner, operation, turn)?;
                // A granted lease for a runtime-owned session anchors on the
                // surviving host, so a later daemon detachment cannot
                // silently release provider-held work.
                if let (Some(anchor), Some(id)) = (self.stable_anchor_pid(owner), status.request_id)
                    && status.reservations.iter().any(|reservation| {
                        reservation.id == id
                            && reservation.granted_at.is_some()
                            && !reservation.cancelled
                            && !reservation.released
                            && reservation.turn_id.is_none()
                            && reservation.owner_pid != Some(anchor)
                    })
                {
                    let _ = broker.operate(
                        owner,
                        waku_protocol::resources::ResourceOperation::Reanchor {
                            id,
                            owner_pid: anchor,
                        },
                    );
                }
                if let Some(id) = status.request_id {
                    if acquiring
                        && !status.borrowed
                        && !self.agent.note_resource(owner, turn, id, broker)
                    {
                        bail!("the agent turn ended during resource acquisition");
                    }
                    if let Some(reservation) = status.reservations.iter().find(|r| r.id == id) {
                        let waiting = reservation.granted_at.is_none() && !reservation.cancelled;
                        let title = if waiting {
                            reservation.waiting_title()
                        } else {
                            format!("Resources: {}", reservation.purpose)
                        };
                        if let Ok(event) = event_to_wire(DriverEvent::Activity {
                            id: Some(format!("resource-{id}")),
                            kind: crate::model::ActivityKind::Tool,
                            title,
                            detail: None,
                            complete: !waiting,
                        }) {
                            let _ = events.send(event);
                        }
                    } else if let Ok(event) = event_to_wire(DriverEvent::Activity {
                        id: Some(format!("resource-{id}")),
                        kind: crate::model::ActivityKind::Tool,
                        title: "Resource reservation ended".into(),
                        detail: None,
                        complete: true,
                    }) {
                        let _ = events.send(event);
                    }
                }
                Ok(ResponsePayload::AgentResources { status })
            }
            Command::AgentListModels => self.agent_model_options(),
            Command::CancelQueuedPrompt { queued_message_id } => {
                self.cancel_queued_prompt(session_id, queued_message_id, &events)
            }
            Command::SetDesktopQueuedPrompt {
                queued_message_id,
                message,
            } => {
                anyhow::ensure!(agent.is_none(), "queue edits require user authority");
                self.set_desktop_queued_prompt(
                    session_id,
                    queued_message_id,
                    message.map(|message| *message),
                )
            }
            command => {
                // The user's next prompt or steer is the resume the held
                // deliveries waited for — release the hold.
                if matches!(command, Command::Prompt { .. } | Command::Steer { .. }) {
                    self.memory_guard.check_admission(session_id)?;
                    if recovery_prompt {
                        anyhow::ensure!(
                            !self.agent.user_stopped(session_id),
                            "the task was stopped by the user"
                        );
                    } else {
                        self.agent.clear_user_stop(session_id);
                    }
                }
                if boss_chat_command
                    && let Command::Steer {
                        prompt,
                        hidden: false,
                        queued_message,
                    } = &command
                {
                    let active_session = self
                        .boss
                        .identity_and_session()
                        .1
                        .ok_or_else(|| anyhow!("there is no active Boss chat"))?;
                    let target_session = active_session;
                    let (submission_id, pending) = self.persist_user_steer_submission(
                        target_session,
                        prompt,
                        queued_message.clone(),
                        true,
                    )?;
                    self.notify_task_state();

                    // A steer can reach the daemon after its original chat
                    // was archived, or while a continuity incident fences
                    // provider calls. Keep the durable submission on the
                    // current Boss chat and tell the originating client that
                    // it was parked instead of silently dropping it.
                    let routed = target_session != session_id;
                    let fenced = self.boss_incident_fenced(target_session);
                    if routed || fenced {
                        let reason = if routed {
                            "The Boss chat rotated; the prompt is queued on the active chat."
                        } else {
                            "The Boss chat is fenced while its provider context is refreshed. The prompt is queued."
                        };
                        events.send(event_to_wire(DriverEvent::SteerRejected {
                            submission_id: None,
                            message: prompt.clone(),
                            reason: reason.into(),
                            reason_i18n: None,
                            hidden: false,
                        })?)?;
                        return Ok(ResponsePayload::Ack);
                    }
                    // A repeated request with the same id is idempotent. A
                    // pending request already owns the provider call; a
                    // settled id is already represented in the transcript.
                    if !pending
                        || !self.agent.record_pending_steer(
                            target_session,
                            crate::agent::AgentPrompt {
                                prompt: prompt.clone(),
                                transport: None,
                                sender: None,
                                queued_id: None,
                                submission_id: Some(submission_id),
                                context: None,
                                hidden: false,
                                report_trigger: None,
                            },
                        )
                    {
                        return Ok(ResponsePayload::Ack);
                    }
                }
                // Daemon-owned `agentAsk`/`agentRenameSelf` requests resolve
                // here — their request ids never reached the provider, so
                // the driver has nothing parked under them. Every attached
                // client hears the settle so cards answered elsewhere drop.
                let settled = if self.agent.resolve_user_input(session_id, &command) {
                    match &command {
                        Command::RespondUserInput { request_id, .. }
                        | Command::ClarifyUserInput { request_id, .. }
                        | Command::CancelUserInput { request_id } => Some(request_id.clone()),
                        _ => None,
                    }
                } else {
                    self.agent.resolve_permission(session_id, &command)
                };
                if let Some(request_id) = settled {
                    if let Ok(wire) = event_to_wire(DriverEvent::RequestSettled { request_id }) {
                        let _ = events.send(wire);
                    }
                    return Ok(ResponsePayload::Ack);
                }
                // Quarantined transfer sessions still take interactive
                // prompts — the sandbox is the boundary, and the quarantine
                // flag only keeps unattended senders (agent prompts,
                // automations) out until the user trusts the transfer.
                let lifecycle = self.runtime_lifecycles.session(session_id);
                let _cancel_owner = matches!(command, Command::Cancel).then(|| lifecycle.lock());
                if let Some((turn_id, history_generation, metadata_revision)) = recovery_cancel {
                    let mut state = self.task_state.lock();
                    let task = state
                        .session_mut(session_id)
                        .ok_or_else(|| anyhow!("the task is unavailable"))?;
                    self.task_store.hydrate(task)?;
                    anyhow::ensure!(
                        task.archived_at.is_none()
                            && task.history_generation == history_generation
                            && task.metadata_revision == metadata_revision
                            && task.turns.last().is_some_and(|turn| {
                                turn.id == turn_id
                                    && (turn.status == crate::model::TurnStatus::Running
                                        || (turn.status == crate::model::TurnStatus::Interrupted
                                            && turn.interruption
                                                == Some(crate::model::TurnInterruption::Daemon)))
                            }),
                        "the task changed before Stop"
                    );
                }
                if matches!(command, Command::Cancel) && cancellation.signalled_operation_settled()
                {
                    // This Stop already signalled and reconciled its exact
                    // operation. Retirement grants no authority over a replacement.
                    return Ok(ResponsePayload::Ack);
                }
                let (driver, immediate_cancel, stable) = {
                    let mut sessions = self.sessions.lock();
                    let entry = sessions.get_mut(&session_id).ok_or_else(|| {
                        let message = format!("daemon session {session_id} is not running");
                        if prompt_configuration.is_some() {
                            anyhow::Error::new(waku_protocol::RpcError::configuration_rejected(
                                message,
                            ))
                        } else {
                            anyhow!(message)
                        }
                    })?;
                    if entry.runtime_id != runtime_id {
                        if prompt_configuration.is_some() {
                            return Err(waku_protocol::RpcError::configuration_rejected(
                                "the selected runtime was replaced before this prompt could start",
                            )
                            .into());
                        }
                        bail!(
                            "daemon session {session_id} belongs to runtime {}, not {runtime_id}",
                            entry.runtime_id
                        );
                    }
                    if let Some(configuration) = &prompt_configuration
                        && entry.provider != configuration.provider
                    {
                        return Err(waku_protocol::RpcError::configuration_rejected(
                            "the prompt's selected provider no longer owns this runtime",
                        )
                        .into());
                    }
                    if let Command::Prompt {
                        runtime_mode: Some(mode),
                        ..
                    } = &command
                    {
                        if entry.mode != *mode && prompt_configuration.is_some() {
                            return Err(waku_protocol::RpcError::configuration_rejected(
                                "permission mode is still changing; retry after the runtime restarts",
                            ).into());
                        }
                        anyhow::ensure!(
                            entry.mode == *mode,
                            "permission mode is still changing; retry after the runtime restarts"
                        );
                    }
                    // Serving a request is activity — the idle reaper must
                    // not reclaim a runtime a client just talked to.
                    entry.last_active = std::time::Instant::now();
                    if let Some(link) = &entry.stable {
                        link.require_available()?;
                    }
                    (
                        entry.driver.clone(),
                        entry.stable.is_none()
                            && matches!(entry.provider, ProviderKind::Codex | ProviderKind::Claude),
                        entry.stable.clone(),
                    )
                };
                if !matches!(command, Command::Cancel) {
                    let owner = driver.clone();
                    if immediate_cancel {
                        cancellation.bind_runtime(runtime_id, move || owner.cancel_from_user());
                    } else if let Some(stable) = stable {
                        // Admission only wakes the waiter. Synchronous host
                        // cancellation and terminal persistence stay ordered.
                        cancellation.bind_runtime(runtime_id, move || {
                            owner.note_user_cancel();
                            stable.wake_configuration_wait();
                        });
                    }
                }
                // Hold settings stable through prompt delivery, without the
                // global session lock. Stop can abort provider confirmation.
                let mut prompt_stopped = false;
                let _prompt_options = if let Some(configuration) = &prompt_configuration {
                    match driver.prepare_prompt_options_with_cancellation(
                        configuration.options.clone(),
                        &|| cancellation.is_cancelled(),
                    ) {
                        Ok(guard) => Some(guard),
                        Err(error) if user_stopped_enqueue(&error, cancellation) => {
                            prompt_stopped = true;
                            None
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    None
                };
                if prompt_configuration.is_some() {
                    if !self
                        .sessions
                        .lock()
                        .get(&session_id)
                        .is_some_and(|entry| entry.runtime_id == runtime_id)
                    {
                        return Err(waku_protocol::RpcError::configuration_rejected(
                            "the runtime changed while applying the prompt settings",
                        )
                        .into());
                    }
                }
                if let Command::ApplyOptions { options } = &command {
                    let mode = decode_enum(&options.mode)?;
                    let result =
                        handle_driver_options_with_cancellation(&driver, options, cancellation)?;
                    if matches!(result, ResponsePayload::OptionsApplied { applied: true }) {
                        if let Some(entry) = self.sessions.lock().get_mut(&session_id)
                            && entry.runtime_id == runtime_id
                        {
                            entry.mode = mode;
                        }
                    }
                    return Ok(result);
                }
                if matches!(command, Command::Cancel) {
                    // This gate excludes the forwarder until the normal Stop
                    // record below is visible, including any late settlement.
                    driver.clear_user_cancel();
                    // Hold parked deliveries until the user's next
                    // prompt, and publish Stop before the provider can settle.
                    self.agent.note_user_stop(session_id);
                    // The lifecycle gate keeps provider events behind the
                    // Stop broadcast. Still cancel if transcript persistence
                    // fails: a storage error must not leave the agent running.
                    driver.cancel();
                    let cancelled = DriverEvent::TurnCancelled;
                    let recorded = record_boss_event(
                        &self.task_state,
                        &self.task_store,
                        session_id,
                        &cancelled,
                    )
                    .and_then(|()| {
                        let Some((turn_id, _, _)) = recovery_cancel else {
                            return Ok(());
                        };
                        let mut state = self.task_state.lock();
                        let Some(task) = state.session_mut(session_id) else {
                            return Ok(());
                        };
                        let Some(turn) = task.turns.last_mut().filter(|turn| {
                            turn.id == turn_id
                                && turn.status == crate::model::TurnStatus::Interrupted
                                && turn.interruption
                                    == Some(crate::model::TurnInterruption::Daemon)
                        }) else {
                            return Ok(());
                        };
                        turn.interruption = Some(crate::model::TurnInterruption::You);
                        state.mark_session_dirty(session_id);
                        self.task_store.save(&mut state)?;
                        Ok(())
                    });
                    events.send(event_to_wire(cancelled)?)?;
                    recorded?;
                    return Ok(ResponsePayload::Ack);
                }
                // Ordinary tasks need the same durable submission identity
                // as Boss chats: a filtered desktop cannot save the accepted
                // steer back into a transcript it no longer receives.
                if !boss_chat_command
                    && let Command::Steer {
                        prompt,
                        hidden: false,
                        queued_message,
                    } = &command
                {
                    let (submission_id, pending) = self.persist_user_steer_submission(
                        session_id,
                        prompt,
                        queued_message.clone(),
                        false,
                    )?;
                    self.notify_task_state();
                    if !pending
                        || !self.agent.record_pending_steer(
                            session_id,
                            crate::agent::AgentPrompt {
                                prompt: prompt.clone(),
                                transport: None,
                                sender: None,
                                queued_id: None,
                                submission_id: Some(submission_id),
                                context: None,
                                hidden: false,
                                report_trigger: None,
                            },
                        )
                    {
                        return Ok(ResponsePayload::Ack);
                    }
                }
                // Settings confirmation may need the event forwarder. Acquire
                // ownership only after it completes, then recheck the runtime.
                let _rewind_prompt_owner = rewind_prompt_guard.as_ref().map(|_| lifecycle.lock());
                if rewind_prompt_guard.is_some() {
                    anyhow::ensure!(
                        self.sessions.lock().get(&session_id).is_some_and(|entry| entry.runtime_id == runtime_id),
                        "the runtime changed before the replacement could be sent"
                    );
                }
                if let Command::Prompt {
                    prompt,
                    turn_id,
                    message_id,
                    hidden,
                    attachments,
                    ..
                } = &command
                {
                    // Publish the submission into the runtime's event stream
                    // before the provider can start the turn. Every attached
                    // client mirrors the user message and its turn from this
                    // event, so the submitting client's own save is no longer
                    // the only record of the prompt — a follower that only
                    // knew the provider's `turnStarted` used to persist a
                    // projection without it, erasing the message for everyone.
                    self.boss.require_active(session_id)?;
                    // A fenced Boss session would record this turn and
                    // then drop the provider call at the ownership fence —
                    // a turn no provider can ever confirm. Refuse the
                    // submission instead of orphaning it.
                    anyhow::ensure!(
                        !self.boss_incident_fenced(session_id),
                        "Boss coordination is fenced while an ownership transition is reconciled"
                    );
                    let submitted_message_id = message_id.unwrap_or_else(Uuid::new_v4);
                    if prompt_stopped
                        && prompt_presentation
                            .as_ref()
                            .is_some_and(|presentation| presentation.from_durable_queue)
                    {
                        return Err(waku_protocol::RpcError::configuration_rejected(
                            "the queued follow-up stayed parked after Stop",
                        )
                        .into());
                    }
                    let transcript_prompt = prompt_presentation
                        .as_ref()
                        .and_then(|presentation| presentation.content.as_ref())
                        .unwrap_or(prompt);
                    let submitted = DriverEvent::PromptSubmitted {
                        message: transcript_prompt.clone(),
                        turn_id: turn_id.unwrap_or_else(Uuid::new_v4),
                        message_id: submitted_message_id,
                        sent_by_task: None,
                        hidden: *hidden,
                        report_trigger: None,
                        reference_context: None,
                    };
                    record_event_with_prompt(
                        &self.task_state,
                        &self.task_store,
                        session_id,
                        &submitted,
                        attachments,
                        prompt_presentation.as_ref(),
                        rewind_prompt_guard.as_ref(),
                    )?;
                    if let DriverEvent::PromptSubmitted {
                        turn_id,
                        message_id,
                        ..
                    } = &submitted
                    {
                        driver.trace_submission(*turn_id, *message_id);
                    }
                    events.send(event_to_wire(submitted)?)?;
                    if prompt_stopped {
                        // Retain accepted input, then let the ordered Stop close
                        // it. Do not route or execute the cancelled instruction.
                        return Ok(ResponsePayload::Ack);
                    }
                    if !*hidden && self.boss.is_boss_principal(session_id) {
                        // A boss op reaching back to the user — a `terminal`
                        // intent — is owed to the client this prompt came
                        // from. Record it while the prompting connection's
                        // subscriber id is still on the request's sink; the
                        // agent sentinel only ever marks connections that
                        // cannot render a terminal anyway.
                        let source = events.source_subscriber_id();
                        if source != u64::MAX {
                            self.boss_prompt_subscribers
                                .lock()
                                .insert(session_id, source);
                        }
                    }
                    if !*hidden && self.boss.is_boss(session_id) {
                        // The chat command guard above already holds the
                        // Boss operation lock — pass it down rather than
                        // re-locking the non-reentrant mutex.
                        if let Some(operation) = _boss_chat_guard.as_ref() {
                            self.capture_boss_instruction(
                                operation,
                                session_id,
                                submitted_message_id,
                                prompt,
                            );
                        }
                        self.route_boss_prompt(session_id, prompt);
                    }
                }
                let mut command = command;
                if let Command::Prompt { prompt, .. } = &mut command {
                    let state = self.task_state.lock();
                    if let Some(session) =
                        state.sessions.iter().find(|entry| entry.id == session_id)
                        && let Some(context) = session.pending_provider_context.as_deref()
                        && super::prompt_delivery::has_provider_switch_handoff(session)
                        && !prompt.starts_with(context)
                    {
                        *prompt = format!("{context}\n\n{prompt}");
                    }
                }
                if let Command::Prompt { prompt, hidden, .. } = &mut command
                    && !*hidden
                {
                    if driver.supports_steer() {
                        // The prompt reaches the provider exactly as typed —
                        // title generation and first-prompt echoes stay
                        // clean — and the session's context blocks follow as
                        // a hidden steer.
                        *prompt = self.boss_outbound_prompt(session_id, std::mem::take(prompt));
                        let result = if immediate_cancel {
                            handle_driver_prompt_with_gate(&driver, command, cancellation)
                        } else {
                            handle_driver_command(&driver, command)
                        }?;
                        if let Err(error) = self.steer_first_prompt_context_with_cancellation(
                            session_id,
                            &driver,
                            immediate_cancel.then_some(cancellation),
                        ) {
                            if !user_stopped_enqueue(&error, cancellation) {
                                return Err(error);
                            }
                        }
                        return Ok(result);
                    }
                    // The agent-surface note, a side chat's parent index,
                    // and project memory ride the first
                    // visible prompt: the wire event above already
                    // published the user's text, so the injected blocks
                    // reach the provider without entering the transcript as
                    // a user message.
                    *prompt =
                        self.prepend_agent_surface(session_id, &driver, std::mem::take(prompt));
                    if let Some(memory) = self.session_memory_block(session_id, &driver) {
                        *prompt = format!("{memory}\n\n{}", std::mem::take(prompt));
                        // The prompt carries it — delivered once sent.
                        self.agent.mark_memory_prepended(session_id);
                    }
                    if let Some(index) = self.side_chat_parent_block(session_id) {
                        *prompt = format!("{index}\n\n{}", std::mem::take(prompt));
                        // The prompt carries it — delivered once sent, no
                        // accept echo to wait on.
                        self.agent.mark_parent_index_prepended(session_id);
                    }
                    if self.boss.is_managed(session_id) {
                        *prompt = self.boss_outbound_prompt(session_id, std::mem::take(prompt));
                    }
                }
                if let Command::Prompt {
                    prompt,
                    hidden: true,
                    ..
                } = &mut command
                    && self.boss.is_counsel(session_id)
                {
                    *prompt = self.boss_outbound_prompt(session_id, std::mem::take(prompt));
                }
                if let Command::Steer {
                    prompt,
                    hidden: true,
                    ..
                } = &command
                {
                    // A client asked for a hidden injection: record it so the
                    // provider's echo republishes as hidden and no attached
                    // client paints a transcript row for it.
                    self.agent.record_pending_steer(
                        session_id,
                        crate::agent::AgentPrompt {
                            prompt: prompt.clone(),
                            transport: None,
                            sender: None,
                            queued_id: None,
                            submission_id: None,
                            context: None,
                            hidden: true,
                            report_trigger: None,
                        },
                    );
                }
                if matches!(command, Command::Compact) && self.boss.is_boss_principal(session_id) {
                    // A manual compact on a Boss principal is telemetry,
                    // never a successful rotation — the journal correlates
                    // it to the session's generation.
                    boss_rotation::record_boss_compaction_signal(
                        &self.data_dir,
                        session_id,
                        Some(runtime_id),
                        waku_boss::rotation_oracle::CompactionStage::Attempted,
                        crate::boss_rotation::CompactionOrigin::DaemonCommand,
                        crate::model::unix_time(),
                    );
                }
                if immediate_cancel && matches!(command, Command::Prompt { .. }) {
                    handle_driver_prompt_with_gate(&driver, command, cancellation)
                } else {
                    handle_driver_command(&driver, command)
                }
            }
        }
    }

    fn shutdown(&self) {
        self.runtime_lifecycles
            .shutting_down
            .store(true, std::sync::atomic::Ordering::Release);
        let ids: HashSet<_> = self
            .runtime_lifecycles
            .locks
            .lock()
            .keys()
            .copied()
            .chain(self.sessions.lock().keys().copied())
            .collect();
        for id in ids {
            drop_detached(self.remove_runtime(id, None, true));
        }
        self.agent.clear();
        let terminals = std::mem::take(&mut *self.terminals.lock());
        drop(terminals);
        self.share.shutdown();
        self.automations.stop();
    }
}
