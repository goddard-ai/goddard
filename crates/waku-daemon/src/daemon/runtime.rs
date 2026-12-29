use super::*;

/// Remove a session's runtime entry under its ownership gate — the shared
/// body of `WakuBackend::remove_runtime`, also driven from detached
/// teardown threads that have no backend handle.
pub(super) fn remove_runtime_entry(
    lifecycles: &RuntimeLifecycles,
    sessions: &Mutex<HashMap<Uuid, RuntimeEntry>>,
    agent: &crate::agent::AgentState,
    repo_maps: &Arc<(Mutex<RepoMaps>, Condvar)>,
    session_id: Uuid,
    expected: Option<Uuid>,
    clear: bool,
) -> Option<RuntimeEntry> {
    let lifecycle = lifecycles.session(session_id);
    let owner = lifecycle.lock();
    let mut sessions = sessions.lock();
    let current = sessions
        .get(&session_id)
        .map(|entry| entry.runtime_id)
        .or(owner.get());
    if expected.is_some_and(|id| current != Some(id)) {
        return None;
    }
    owner.set(None);
    let removed = sessions.remove(&session_id);
    drop(sessions);
    if clear {
        agent.clear_session(session_id);
    } else {
        agent.revoke_session(session_id);
        agent.note_driver_event(session_id, &DriverEvent::ProcessExited);
        agent.take_daemon_interrupt(session_id);
    }
    repo_maps.0.lock().sessions.remove(&session_id);
    if let Some(entry) = &removed {
        entry.driver.begin_shutdown();
    }
    removed
}

impl WakuBackend {
    /// Start a provider runtime for `session_id` and forward its events into
    /// `events`, which must already target the new `runtime_id`.
    ///
    /// Shared by client `Start` requests and the agent commands' cold start:
    /// both mint the session's scoped credential (when the daemon's agent
    /// tools are enabled) and both run the forwarder that tracks turns,
    /// drains queued agent prompts, and attributes accepted steers.
    pub(super) fn spawn_runtime(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        provider: ProviderKind,
        mut options: DriverStartOptions,
        events: EventSink,
    ) -> anyhow::Result<(DriverHandle, bool)> {
        let _admission = self.idle_shutdown.enter()?;
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let owner = lifecycle.lock();
        let result = (|| {
            self.memory_guard.check_admission(session_id)?;
            anyhow::ensure!(
                !self
                    .runtime_lifecycles
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire),
                "daemon is shutting down"
            );
            anyhow::ensure!(
                !self.removed_session_ids.lock().contains(&session_id),
                "task {session_id} was removed"
            );
            // Older saves could pair a new provider with the outgoing
            // provider's cursor. Open a fresh thread with transcript access.
            if options
                .provider_cursor
                .as_ref()
                .is_some_and(|cursor| cursor.provider() != provider)
            {
                options.provider_cursor = None;
                options.read_own_transcript = true;
            }
            if owner.get().is_none() && !self.boss.is_managed(session_id) {
                self.retire_disconnected_turn(session_id)?;
            }
            if provider == ProviderKind::Antigravity {
                let mut state = self.task_state.lock();
                if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id) {
                    self.task_store.hydrate(session)?;
                    anyhow::ensure!(
                        !session.uses_antigravity_terminal(),
                        "this Antigravity task opens in the desktop terminal"
                    );
                }
            }
            if provider == ProviderKind::Codex {
                let mut state = self.task_state.lock();
                if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id)
                    && session.friend_peer_id.is_some()
                {
                    self.task_store.hydrate(session)?;
                    if session.awaiting_first_friend_reply() {
                        options.read_own_transcript = true;
                        // A thread opened before its first turn may never have
                        // written a rollout. Keep a thread with a saved goal.
                        if session.thread_goal.is_none()
                            && matches!(
                                options.provider_cursor,
                                Some(ProviderResumeCursor::Codex { .. })
                            )
                        {
                            options.provider_cursor = None;
                        }
                    }
                }
            }
            drop_detached(self.remove_runtime(session_id, None, false));
            owner.set(Some(runtime_id));
            self.spawn_runtime_inner(session_id, runtime_id, provider, options, events.clone())
        })();
        if result.is_err() {
            drop_detached(self.remove_runtime(session_id, Some(runtime_id), false));
            events
                .for_session(session_id, runtime_id)
                .end_session_runtime();
        }
        result
    }

    // Called under the lifecycle lock with no runtime owner. A lost provider
    // can leave a started turn running in storage. Otherwise the next prompt
    // looks like an echo and never gets its own transcript row.
    fn retire_disconnected_turn(&self, session_id: Uuid) -> anyhow::Result<()> {
        use waku_protocol::transcript::TranscriptWindowTarget;
        // Check the index outside the state lock. Ordinary cold starts must
        // not hydrate the entire task just to check the last turn.
        let Some(window) = self.task_store.read_transcript_window_with_options(
            session_id,
            &TranscriptWindowTarget::Latest,
            1,
            4096,
            None,
            true,
        )?
        else {
            return Ok(());
        };
        let Some(turn) = window.turns.iter().max_by_key(|turn| turn.turn_count) else {
            return Ok(());
        };
        // An unstarted turn may be the new prompt saved before Start.
        if turn.status != TurnStatus::Running || !turn.provider_turn_started {
            return Ok(());
        }
        let mut state = self.task_state.lock();
        if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id)
            && (session.status == SessionStatus::Idle || session.is_busy())
        {
            self.task_store.hydrate(session)?;
            if session.active_turn_id() == Some(turn.id) {
                apply_daemon_interrupt(session, None);
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
        }
        Ok(())
    }

    fn spawn_runtime_inner(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        provider: ProviderKind,
        options: DriverStartOptions,
        events: EventSink,
    ) -> anyhow::Result<(DriverHandle, bool)> {
        let (wake, _wake_events) = smol::channel::bounded(1);
        let (event_sender, event_receiver) = driver::event_channel(wake);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let event_sender = event_sender.with_process_anchor(self.memory_guard.anchor(runtime_id));
        let resumable = options.provider_cursor.is_some();
        let timeline = (provider == ProviderKind::Devin).then(|| {
            self.provider_timeline
                .runtime(session_id, runtime_id, resumable)
        });
        let event_sender = match &timeline {
            Some(timeline) => event_sender.with_timeline(timeline.clone()),
            None => event_sender,
        };
        let cwd = options.cwd.clone();
        let mut options = options;
        self.boss.require_active(session_id)?;
        // The Counsel experiment gates its chat's runtime like its
        // operations: off means no launch, and queued work stays parked.
        if self.boss.is_counsel(session_id) {
            anyhow::ensure!(
                self.counsel_enabled(),
                "Counsel is disabled by the experiment setting"
            );
        }
        if self.boss.is_boss_principal(session_id) {
            self.ensure_coordinator_available(session_id)?;
        }
        let managed = self.boss.is_managed(session_id);
        let employee_snapshot = self.boss.employee(session_id);
        let environment = self
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.environment())
            .unwrap_or_default();
        if let Some(employee) = &employee_snapshot && self.verify_employee_launches() {
            anyhow::ensure!(
                provider == ProviderKind::Codex
                    && !environment.is_cloud()
                    && !environment.is_sandbox(),
                "Cannot verify Auto. Select a compatible local Codex provider"
            );
            anyhow::ensure!(
                options.mode == employee.verified_runtime_mode(),
                "Employee access differs from the assignment. Resume through Boss"
            );
            options.allow_model_fallback = false;
        }
        if managed {
            self.boss
                .set_project_context(session_id, options.cwd.clone());
            // OpenCode registers MCP servers by directory on its shared
            // native service. Other employees retain the ordinary task cwd;
            // sandbox guests already have an isolated provider service.
            if self.boss.is_boss_principal(session_id)
                || self.boss.is_counsel(session_id)
                || (provider == ProviderKind::OpenCode && !environment.is_sandbox())
            {
                options.cwd = self.boss.workspace(session_id)?;
            }
            self.boss.reset_context(session_id);
            options.read_own_transcript = true;
            options.computer_use_enabled &= employee_snapshot
                .as_ref()
                .is_some_and(|employee| employee.permissions.computer_use);
        }
        // A projectless workspace is daemon-owned scratch state: its
        // directory can vanish between draft creation and the first prompt —
        // emptied trash, an archive sweep, a client that provisioned it on a
        // stale listing. Restore unzips its archive or recreates it empty
        // instead of failing the launch on a path the user never manages.
        // Any other missing cwd is a real problem and fails here with the
        // path named, not inside the provider's spawn error.
        if !options.cwd.is_dir() && crate::projectless::is_projectless_path(&options.cwd) {
            crate::projectless::restore_workspace(&options.cwd).with_context(|| {
                format!(
                    "could not recreate the task's projectless workspace {}",
                    options.cwd.display()
                )
            })?;
        }
        if !options.cwd.is_dir() {
            bail!(
                "the task's working directory does not exist: {}",
                options.cwd.display()
            );
        }
        // The credential exists before the process does so it can travel
        // with the runtime's launch environment. A missing CLI or unset
        // daemon address disables injection for this launch only. Either
        // agent surface — task tools or settings writes — gets it injected,
        // as does a session whose own transcript is meant to be read back
        // (a provider-switch handoff or a side chat): its scoped read works
        // without the cross-task surface.
        let daemon_settings = self.settings.get();
        // Computer Use is experimental: the enable flag only counts while the
        // experiment opt-in is on, whatever a client or a hand-edited settings
        // document sent over the wire.
        options.computer_use_enabled = crate::computer_use::resolve_enabled(
            options.computer_use_enabled,
            daemon_settings.computer_use_experiment_enabled,
        );
        // A cloud task runs on the provider's hosted environment — nothing
        // local executes, so the launch injections below (agent surface,
        // subagents, workspace code-map index, integrations) would all point
        // at a host the remote side cannot see. They stay off for cloud launches.
        let cloud_launch = environment.is_cloud();
        // The native helper and the REPL approval channel live on this host.
        // A cloud process or sandbox guest cannot reach either one directly.
        options.computer_use_enabled &= !cloud_launch && !environment.is_sandbox();
        if (managed || session_id == self.duo_session_id()) && cloud_launch {
            bail!("Boss roles require a provider runtime that can reach this daemon");
        }
        if !cloud_launch {
            match self.agent_launch_env(session_id) {
                Ok(launch) => {
                    #[cfg(test)]
                    if let Some(observe) = &self.runtime_test_env {
                        observe(&launch);
                    }
                    options.agent = Some(launch);
                }
                Err(error) if managed => {
                    return Err(error.context("Boss requires its scoped agent surface"));
                }
                Err(error) => {
                    eprintln!(
                        "goddard-daemon: agent surface unavailable for session {session_id}: {error:#}"
                    );
                    // Without the launch env no `goddard-agent` exists to
                    // report this, so the transcript carries the reason.
                    let detail = format!("{error:#}");
                    let pair = localized!("errors.agent_surface_unavailable", error = &detail);
                    if let Ok(wire) = event_to_wire(DriverEvent::localized_notice(pair)) {
                        let _ = events.send(wire);
                    }
                }
            }
        }
        // Named subagents ride the launch with the runtime: the fixed roster
        // resolves its models through the same class map routing uses, so
        // routing and subagents share one user-editable map. Do not hand a
        // no-op driver the roster: that makes an enabled experiment look
        // successful while the provider silently ignores it.
        if !managed
            && session_id != self.duo_session_id()
            && !cloud_launch
            && daemon_settings.subagents_enabled
        {
            match crate::subagents::support_for(provider) {
                crate::subagents::SupportLevel::Unsupported => {
                    if let Ok(wire) = event_to_wire(DriverEvent::localized_error(localized!(
                        "errors.subagents_unsupported_provider",
                        provider = provider.display_name()
                    ))) {
                        let _ = events.send(wire);
                    }
                }
                crate::subagents::SupportLevel::Supported
                | crate::subagents::SupportLevel::Advisory => {
                    options.subagents = Some(crate::subagents::spec_for(
                        provider,
                        daemon_settings.provider_route_classes.get(&provider),
                        &daemon_settings.route_classes,
                    ));
                }
            }
        }
        // Auto-mode permission review rides the same credential-backed
        // evaluation provider as routing. Unconfigured leaves each driver's
        // ask-the-user path — a provider missing its credential would only
        // fail closed there too, so it is withheld the same way rather than
        // spending a doomed call and a decision-log row on every request.
        options.eval = crate::inference::resolve_eval(&daemon_settings, &self.inference_secrets);
        // Keep one background index per local workspace warm so the agent's
        // first precise map request can return immediately. The index itself
        // stays out of the prompt unless the agent asks for it.
        if !cloud_launch && options.agent.is_some() {
            let build_index = {
                let mut maps = self.repo_maps.0.lock();
                maps.sessions.insert(session_id, options.cwd.clone());
                !maps.indexes.contains_key(&options.cwd)
            };
            if build_index {
                spawn_repo_map_refresh(&self.repo_maps, options.cwd.clone());
            }
        }
        // Connected integrations keep their provider-neutral MCP descriptions.
        // Computer Use is owned separately by the task-scoped CLI service.
        options.mcp_servers = if managed {
            let grants = employee_snapshot
                .as_ref()
                .map(|employee| employee.permissions.integration_ids.clone())
                .unwrap_or_default();
            if crate::integrations::deliver::uses_acp(provider)
                && !self.integrations.http_mcp_supported(provider)
                && (!daemon_settings.integrations.is_empty()
                    || daemon_settings.mcp_servers.iter().any(|server| {
                        matches!(
                            server.transport,
                            waku_protocol::integrations::McpServerTransport::Http { .. }
                        )
                    }))
            {
                bail!(
                    "this provider cannot yet enforce persona-scoped MCP access; choose a provider with session MCP support"
                );
            }
            self.integrations.scoped_mcp_servers(session_id, &grants)
        } else if cloud_launch {
            Vec::new()
        } else {
            self.integrations.launch_mcp_servers(provider)
        };
        if employee_snapshot.as_ref().is_some_and(|employee| {
            employee.work_goal == waku_protocol::boss::EmployeeGoal::Assistant
        }) && let Some(agent) = &options.agent
        {
            options.mcp_servers.retain(|server| match server {
                driver::McpServerSpec::Stdio { name, .. } | driver::McpServerSpec::Http { name, .. } => {
                    name != "goddard_workspace"
                }
            });
            options.mcp_servers.push(driver::McpServerSpec::Stdio {
                name: "goddard_workspace".into(),
                command: agent.cli_path.clone(),
                args: vec!["__workspace-mcp".into()],
                env: Default::default(),
            });
        }
        options.http_mcp_capability_recorder = if crate::integrations::deliver::uses_acp(provider) {
            let integrations = self.integrations.clone();
            Some(Arc::new(move |supported| {
                if let Err(error) = integrations.record_http_mcp_capability(provider, supported) {
                    eprintln!(
                        "goddard-mcp: could not record {} HTTP capability: {error:#}",
                        provider.display_name()
                    );
                }
            }) as Arc<dyn Fn(bool) + Send + Sync>)
        } else {
            None
        };
        let prepared_plan = self
            .prepare_plan_delivery(
                session_id,
                runtime_id,
                provider,
                &options,
                employee_snapshot.as_ref(),
            )
            .map_err(|error| {
                if let Some(binding) = employee_snapshot
                    .as_ref()
                    .filter(|employee| {
                        employee.assignment_kind
                            == waku_protocol::boss::PlanAssignmentKind::Implementation
                    })
                    .and_then(|employee| employee.plan_binding.clone())
                {
                    let failure = super::plan_delivery::classify_plan_failure(&error);
                    if let Err(record) = self.boss.record_plan_readiness(
                        session_id,
                        waku_protocol::boss::PlanReadiness {
                            binding,
                            attempt: runtime_id,
                            runtime_generation: runtime_id,
                            phase: waku_protocol::boss::PlanReadinessPhase::Blocked,
                            delivered: false,
                            acknowledged: false,
                            failure: Some(failure),
                        },
                        true,
                    ) {
                        eprintln!("could not record required-plan preparation blocker: {record:#}");
                    }
                }
                error
            })?;
        // A sandboxed session runs its provider inside a shuru VM — never on
        // the host. Every setup failure fails the task rather than silently
        // falling back to a local process.
        if environment.is_sandbox() {
            if !daemon_settings.sandbox_experiment_enabled {
                bail!(
                    "this task was created with the Sandbox VM environment, but the sandbox experiment is off"
                );
            }
            let launch = crate::sandbox::launch_for_provider(
                provider,
                &options.cwd,
                &self.data_dir,
                |status| {
                    // Launch progress is ephemeral — it exists to name the
                    // Connecting phase, never to enter the transcript.
                    if let Ok(wire) = event_to_wire(DriverEvent::SandboxSetup(status)) {
                        let _ = events.send_ephemeral(wire);
                    }
                },
            )
            .context("could not prepare the sandbox VM")?;
            options.binary = launch.binary;
            options.cwd = launch.cwd;
            options.sandbox = Some(launch.vm);
            // The agent surface's daemon address is this host's loopback —
            // unreachable from inside the guest. The headless computer-use
            // bridge is host-side too, so it is off in the sandbox.
            options.agent = None;
            options.computer_use_enabled = false;
        }
        let computer_use_start_error = if options.computer_use_enabled {
            match driver::ComputerUseRuntime::start(event_sender.clone()) {
                Ok(mut runtime) => {
                    runtime.bind_task(session_id, &options.cwd, self.task_store.blobs());
                    options.computer_use_runtime = Some(runtime);
                    None
                }
                Err(error) => {
                    options.computer_use_enabled = false;
                    Some(error)
                }
            }
        } else {
            None
        };
        // The agent-surface instruction reaches the session through whichever
        // channel its provider offers; first-prompt context needs the launch's
        // scopes for drivers without a native channel. A failed start revokes
        // the credential and this record together.
        if let Some(agent_env) = &options.agent {
            self.agent.note_surface(session_id, agent_env.scope());
        }
        // A launch that never came up keeps no credential.
        let sandboxed_launch = options.sandbox.is_some();
        let mode = options.mode;
        let initial_options = SessionOptions {
            mode,
            model: options.model.clone(),
            reasoning_effort: options.reasoning_effort.clone(),
            service_tier: options.service_tier.clone(),
            context_window: options.context_window.clone(),
        };
        let (handle, stable) = self.start_runtime_driver(
            session_id,
            runtime_id,
            provider,
            options,
            event_sender,
            cloud_launch,
            employee_snapshot.as_ref(),
        )?;
        if prepared_plan.is_some()
            && handle.agent_surface_delivery() == driver::AgentSurfaceDelivery::Absent
        {
            handle.begin_shutdown();
            bail!("plan delivery unsupported: adapter omitted scoped control transport");
        }
        let plan_gate = prepared_plan.map(|prepared| {
            prepared.attach(
                handle.clone(),
                events.clone(),
                self.runtime_lifecycles.session(session_id),
                runtime_id,
            )
        });
        // A recovered attempt's withheld briefs deliver through the verified
        // boundary immediately — they must not wait behind a fresh prompt.
        if let Some(gate) = &plan_gate {
            gate.resume_pending();
        }
        let handle = plan_gate.as_ref().map_or(handle.clone(), |gate| {
            DriverHandle::from_control(gate.clone())
        });
        let handle = self.coordinator_driver(session_id, handle).with_timeline(timeline);
        // Fresh admission or matching confirmed inventory can seed wrappers
        // that deliberately prohibit retuning (such as a frozen plan).
        let handle = if stable
            .as_ref()
            .is_none_or(|link| link.initial_configuration_confirmed())
        {
            handle.with_initial_options(initial_options)
        } else {
            handle
        };
        handle.trace(driver::timeline::Event::RuntimeCreated);
        let computer_use_available = handle.computer_use_available();
        if let Some(error) = computer_use_start_error {
            let error = format!("{error:#}");
            let pair = localized!("errors.computer_use_start_failed", error = &error);
            if let Ok(wire) = event_to_wire(DriverEvent::localized_notice(pair)) {
                let _ = events.send(wire);
            }
        }
        if sandboxed_launch {
            // The provider process is up — clear the launch phase so the
            // transcript's indicator falls back to its ordinary working state.
            if let Ok(wire) = event_to_wire(DriverEvent::SandboxSetup(
                waku_protocol::model::SandboxSetupStatus::Ready,
            )) {
                let _ = events.send_ephemeral(wire);
            }
        }
        self.register_runtime_forwarder(
            session_id,
            RuntimeEntry {
                mode,
                _admission: Some(self.idle_shutdown.enter()?),
                plan_gate,
                runtime_id,
                driver: handle.clone(),
                stable,
                last_active: std::time::Instant::now(),
                resumable,
                computer_use_available,
                provider,
                cwd,
            },
            event_receiver,
            events,
        )?;
        Ok((handle, computer_use_available))
    }

    fn start_runtime_driver(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        provider: ProviderKind,
        options: DriverStartOptions,
        sender: driver::DriverEventSender,
        cloud: bool,
        employee: Option<&waku_protocol::boss::BossEmployee>,
    ) -> anyhow::Result<(DriverHandle, Option<crate::stable_runtime::StableLink>)> {
        #[cfg(test)]
        if let Some(start) = &self.runtime_test_start {
            return start(provider, options, sender).map(|handle| (handle, None));
        }
        // Both launch paths hold the session lifecycle gate. Use the same
        // ownership snapshot for routing and for the legacy launch guard.
        let owner = self.task_store.stable_link(session_id)?;
        let root = self.stable_runtime_root(provider);
        #[cfg(unix)]
        let root = if root.is_some() || provider != ProviderKind::Codex || cloud {
            root
        } else if let Some(owner) = &owner {
            // Switching the experiment off stops new admissions. Only a
            // matching default host may take back an existing attachment.
            crate::stable_runtime::existing_default_root(&self.data_dir, owner)
        } else if self.settings.stable_runtime_experiment_enabled()
            && !crate::stable_runtime::configured(None)
            && crate::stable_runtime::eligible_codex_launch(&options)
            && self.task_state.lock().sessions.iter().any(|session| {
                session.id == session_id && session.has_started() && !session.incognito
            })
        {
            Some(crate::stable_runtime::default_root(&self.data_dir))
        } else {
            None
        };
        if let Some(employee) = employee
            && self.verify_employee_launches()
        {
            anyhow::ensure!(
                owner.is_none() && root.is_none(),
                "Cannot verify employee Auto on the stable host. Use local Codex without a stable attachment"
            );
            return self
                .verified_employee_driver(employee, runtime_id, options, sender)
                .map(|handle| (handle, None));
        }
        if let Some(root) = root {
            #[cfg(not(unix))]
            anyhow::bail!(
                "stable runtime requires a Unix host (requested {})",
                root.display()
            );
            #[cfg(unix)]
            {
                // Stable replay owns the transcript. Admission must not create
                // a provider whose output has no durable product session.
                {
                    let mut state = self.task_state.lock();
                    let session = state
                        .sessions
                        .iter_mut()
                        .find(|session| session.id == session_id)
                        .ok_or_else(|| anyhow!("save the task before starting a stable runtime"))?;
                    self.task_store.hydrate(session)?;
                    anyhow::ensure!(
                        session.has_started() && !session.incognito,
                        "stable runtime requires a saved, persistent task"
                    );
                    state.mark_session_dirty(session_id);
                    self.task_store.save(&mut state)?;
                }
                let (handle, stable) = crate::stable_runtime::start_link(
                    self,
                    &self.task_store,
                    session_id,
                    runtime_id,
                    provider,
                    &options,
                    sender,
                    &root,
                    None,
                )?;
                return Ok((handle, Some(stable)));
            }
        }
        // Opt-in controls new admissions. Losing it on restart cannot
        // transfer a surviving task to a second, in-process provider.
        anyhow::ensure!(
            owner.is_none(),
            "this task belongs to the stable runtime; restore its original runtime settings to reconnect before switching drivers"
        );
        let handle = if cloud {
            driver::start_cloud(provider, options, sender)?
        } else {
            driver::start_local(provider, options, sender)?
        };
        Ok((handle, None))
    }

    /// Revoke only the owner being removed. A launch attempt can own credentials
    /// before it owns a driver entry; delayed cleanup must cover that case too.
    pub(super) fn remove_runtime(
        &self,
        session_id: Uuid,
        expected: Option<Uuid>,
        clear: bool,
    ) -> Option<RuntimeEntry> {
        remove_runtime_entry(
            &self.runtime_lifecycles,
            &self.sessions,
            &self.agent,
            &self.repo_maps,
            session_id,
            expected,
            clear,
        )
    }

    /// Publish the runtime before any buffered driver event can be consumed.
    pub(super) fn register_runtime_forwarder(
        &self,
        session_id: Uuid,
        entry: RuntimeEntry,
        event_receiver: crossbeam_channel::Receiver<DriverEvent>,
        events: EventSink,
    ) -> anyhow::Result<std::thread::JoinHandle<()>> {
        let _admission = self.idle_shutdown.enter()?;
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let owner = lifecycle.lock();
        let runtime_id = entry.runtime_id;
        owner.set(Some(runtime_id));
        let forwarder_handle = entry.driver.clone();
        let agent = self.agent.clone();
        let task_state = self.task_state.clone();
        let task_store = self.task_store.clone();
        let sessions = self.sessions.clone();
        let lifecycles = self.runtime_lifecycles.clone();
        let automations = self.automations.clone();
        let boss = self.boss.clone();
        let auto_prompts = self.auto_prompts.clone();
        let repo_maps = self.repo_maps.clone();
        let retirement_events = events.clone();
        // Hold registration through thread creation. The forwarder's first
        // sessions lock cannot succeed until its entry is visible, even when
        // the provider has already buffered Connected or ProcessExited.
        let mut registered = self.sessions.lock();
        let previous = registered.insert(session_id, entry);
        if let Some(previous) = &previous {
            previous.driver.begin_shutdown();
        }
        drop_detached(previous);
        let name = format!("goddard-daemon-events-{session_id}");
        let forward = move || {
            let _admission = _admission;
            forward_driver_events(
                session_id,
                runtime_id,
                event_receiver,
                events,
                forwarder_handle,
                agent,
                task_state,
                task_store,
                sessions,
                lifecycles,
                automations,
                boss,
                auto_prompts,
                repo_maps,
            );
        };
        #[cfg(test)]
        let forwarding = match &self.runtime_test_forward {
            Some(spawn) => spawn(name, Box::new(forward)),
            None => std::thread::Builder::new().name(name).spawn(forward),
        };
        #[cfg(not(test))]
        let forwarding = std::thread::Builder::new().name(name).spawn(forward);
        let forwarding = forwarding.context("could not start daemon event forwarding thread");
        drop(registered);
        if forwarding.is_err() {
            drop_detached(self.remove_runtime(session_id, Some(runtime_id), false));
            retirement_events
                .for_session(session_id, runtime_id)
                .end_session_runtime();
        }
        forwarding
    }

    /// Mint the runtime's scoped credential and assemble the environment the
    /// provider launch receives. The shim directory lives beside the daemon
    /// database so shared-service providers have somewhere private to put a
    /// per-session launcher.
    pub(super) fn agent_launch_env(
        &self,
        session_id: Uuid,
    ) -> anyhow::Result<crate::agent::AgentLaunchEnv> {
        let daemon_address = self
            .daemon_address
            .lock()
            .clone()
            .ok_or_else(|| anyhow!("the daemon's bound address is unknown"))?;
        #[cfg(test)]
        let cli_path = match &self.runtime_test_cli {
            Some(path) => path.clone(),
            None => crate::agent::agent_cli_path(self.build_commit)?,
        };
        #[cfg(not(test))]
        let cli_path = crate::agent::agent_cli_path(self.build_commit)?;
        let shim_directory = self
            .task_store
            .path()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("agent")
            .join(session_id.to_string());
        let settings = self.settings.get();
        // `side_chat_of` is a list column, so a skeleton answers this
        // without a hydrate.
        let parent_task_id = self
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.side_chat_of);
        Ok(crate::agent::AgentLaunchEnv {
            token: self.agent.mint(session_id),
            task_id: session_id,
            parent_task_id,
            daemon_address,
            cli_path,
            shim_directory,
            task_tools: settings.agent_tools_enabled
                || self.boss.is_managed(session_id)
                || session_id == self.duo_session_id(),
            settings_writes: settings.agent_settings_enabled
                && !self.boss.is_managed(session_id)
                && session_id != self.duo_session_id(),
            boss: self.boss.is_boss_principal(session_id) || self.boss.is_counsel(session_id),
            // `memory` rides the bucket store the Boss experiment owns, and
            // only a session with a real registered project has a shared
            // bucket to reach — Boss principals keep their own channel.
            memory: settings.boss_experiment_enabled
                && !self.boss.is_boss_principal(session_id)
                && self.session_memory_project(session_id).is_some(),
            resource_reservation: self
                .boss
                .employee(session_id)
                .and_then(|employee| employee.ticket)
                .and_then(|ticket| ticket.reservation),
        })
    }

    /// Return the live driver for `session_id`, cold-starting it from the
    /// stored task's provider cursor and saved options when no runtime is
    /// running.
    pub(crate) fn ensure_agent_runtime(
        &self,
        session_id: Uuid,
        events: &EventSink,
    ) -> anyhow::Result<(Uuid, DriverHandle)> {
        self.ensure_queued_runtime(session_id, events, None)
    }

    pub(super) fn ensure_queued_runtime(
        &self,
        session_id: Uuid,
        events: &EventSink,
        queued_id: Option<Uuid>,
    ) -> anyhow::Result<(Uuid, DriverHandle)> {
        self.memory_guard.check_admission(session_id)?;
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        anyhow::ensure!(
            !self
                .runtime_lifecycles
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire),
            "daemon is shutting down"
        );
        // Only the first parked coordinator input owns the next launch. A
        // later follow-up must not retune the current turn or jump the queue.
        if queued_id.is_some()
            && self.boss.is_chat_coordinator(session_id)
            && !self.agent.has_open_turn(session_id)
            && !self.agent.is_working(session_id)
        {
            let next = {
                let mut state = self.task_state.lock();
                let session = state
                    .session_mut(session_id)
                    .context("missing coordinator")?;
                self.task_store.hydrate(session)?;
                session
                    .queued_messages
                    .iter()
                    .find(|m| m.is_agent_owned())
                    .and_then(|m| m.configuration.as_ref().map(|_| m.id))
            };
            // Only a human submission validated at intake can authorize a
            // permission change. Never take the grant from a queue mirror.
            if let Some(id) = next
                && let Some(configuration) = self.boss.accepted_chat_submission(id)
                    .and_then(|saved| saved.configuration)
            {
                let incompatible = self.sessions.lock().get(&session_id).is_some_and(|entry| {
                    entry.mode != configuration.options.mode
                        || entry.provider != configuration.provider
                });
                let changed = {
                    let mut state = self.task_state.lock();
                    let session = state
                        .session_mut(session_id)
                        .context("missing coordinator")?;
                    let Some(first) = session.queued_messages.iter().find(|m| m.is_agent_owned()) else {
                        anyhow::bail!("Queued request was cancelled");
                    };
                    anyhow::ensure!(
                        first.id == id && first.configuration.as_ref() == Some(&configuration),
                        "Queued request changed before launch"
                    );
                    let changed =
                        waku_protocol::PromptConfiguration::for_session(session) != configuration;
                    if changed {
                        anyhow::ensure!(
                            session.provider == configuration.provider,
                            "Switch the request provider before continuing this conversation"
                        );
                        waku_protocol::task_metadata::TaskMetadataEdit::Configuration {
                            configuration,
                            auto_route: false,
                            route_decision: None,
                        }
                        .apply(session);
                        state.mark_session_dirty(session_id);
                        self.task_store.save(&mut state)?;
                    }
                    changed
                };
                if changed || incompatible {
                    self.remove_runtime(session_id, None, false);
                }
            }
        }
        if let Some(entry) = self.sessions.lock().get_mut(&session_id) {
            entry.last_active = std::time::Instant::now();
            return Ok((entry.runtime_id, entry.driver.clone()));
        }
        // Before the daemon binds, a coordinator cannot get its scoped
        // agent surface yet. Keep those prompts parked for the next drain.
        let can_dispatch = queued_id.is_some() && self.daemon_address.lock().is_some();
        match self.launch_agent_runtime(session_id, events) {
            Ok(runtime) => Ok(runtime),
            Err(error) => {
                // Under the launch lock, remove only this undispatched prompt.
                // A restart can restore the durable queue before the agent queue.
                if can_dispatch
                    && let Some(id) = queued_id
                    && self.boss.is_chat_coordinator(session_id)
                    && (self.boss.is_chat_submission(id)
                        || self.boss.chat_handoff_target(id) == Some(session_id))
                    && super::prompt_delivery::unmirror_agent_queued_prompt(
                        &self.task_state,
                        &self.task_store,
                        session_id,
                        id,
                    )?
                {
                    self.agent.remove_queued(session_id, id);
                    self.boss.record_chat_launch_failure(
                        session_id,
                        id,
                        crate::model::unix_time(),
                    )?;
                }
                Err(error)
            }
        }
    }

    fn launch_agent_runtime(
        &self,
        session_id: Uuid,
        events: &EventSink,
    ) -> anyhow::Result<(Uuid, DriverHandle)> {
        let (provider, options) = {
            let mut state = self.task_state.lock();
            let index = state
                .sessions
                .iter()
                .position(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("task {session_id} is unknown to the daemon"))?;
            self.task_store
                .hydrate(&mut state.sessions[index])
                .context("could not load the task's stored state")?;
            let session = &state.sessions[index];
            anyhow::ensure!(
                session.archived_at.is_none(),
                "task {session_id} is archived"
            );
            let cwd = session
                .workspace
                .path()
                .map(Path::to_path_buf)
                .or_else(|| {
                    state
                        .projects
                        .iter()
                        .find(|project| project.id == session.project_id)
                        .map(|project| project.path.clone())
                })
                .ok_or_else(|| anyhow!("task {session_id} has no project to run in"))?;
            let provider = session.provider;
            let options = DriverStartOptions {
                binary: self.provider_binary(provider)?,
                cwd,
                mode: session.runtime_mode,
                model: session.model.clone(),
                reasoning_effort: session.reasoning_effort.clone(),
                service_tier: session.service_tier.clone(),
                context_window: session.context_window.clone(),
                agent_preset: session.agent_preset.clone(),
                computer_use_enabled: self.settings.get().computer_use_enabled,
                agent: None,
                // A switched or side-chat task cold-started this way still
                // gets the read surface — the session is hydrated here.
                read_own_transcript: session.side_chat_of.is_some()
                    || !session.suspended_provider_sessions.is_empty()
                    || session.pending_provider_context.is_some(),
                subagents: None,
                computer_use_runtime: None,
                mcp_servers: Vec::new(),
                http_mcp_capability_recorder: None,
                provider_cursor: session.provider_cursor.clone(),
                eval: None,
                sandbox: None,
                allow_model_fallback: false,
                ephemeral: false,
            };
            (provider, options)
        };
        let runtime_id = Uuid::new_v4();
        let sink = events.begin_session_runtime(session_id, runtime_id);
        let (handle, _) =
            match self.spawn_runtime(session_id, runtime_id, provider, options, sink.clone()) {
                Ok(launch) => launch,
                Err(error) => {
                    sink.end_session_runtime();
                    return Err(error);
                }
            };
        Ok((runtime_id, handle))
    }
}

#[cfg(all(test, unix))]
#[path = "tests/chat_investigation.rs"]
mod chat_investigation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_task_open_retires_only_a_started_idle_turn() {
        let root = std::env::temp_dir().join(format!("resume-{}", Uuid::new_v4()));
        let (backend, id) = super::super::tests::surface_test_backend(&root);
        let turn_id = {
            let mut state = backend.task_state.lock();
            let session = state.session_mut(id).unwrap();
            backend.task_store.hydrate(session).unwrap();
            let turn_id = session.begin_turn("previous");
            session.status = SessionStatus::Idle;
            backend.task_store.save(&mut state).unwrap();
            turn_id
        };
        backend.retire_disconnected_turn(id).unwrap();
        {
            let mut state = backend.task_state.lock();
            let session = state.session_mut(id).unwrap();
            assert_eq!(session.active_turn_id(), Some(turn_id));
            session.mark_active_turn_provider_started();
            backend.task_store.save(&mut state).unwrap();
        }
        backend.retire_disconnected_turn(id).unwrap();
        let mut restored = backend.task_store.load_session_detail(id).unwrap().unwrap();
        let previous = restored.turns.last().unwrap();
        assert_eq!(previous.id, turn_id);
        assert_eq!(previous.status, TurnStatus::Interrupted);
        let next = Uuid::new_v4();
        assert!(restored.adopt_submitted_prompt("next", next, Uuid::new_v4(), None, false, None));
        assert_eq!(restored.active_turn_id(), Some(next));
    }
}

/// A cancelled or archived request can still have outstanding driver handles.
/// Check authority at dispatch and never grant direct computer use.
struct CoordinatorDriver {
    inner: DriverHandle,
    session_id: Uuid,
    boss: Arc<crate::boss::BossService>,
    task_state: Arc<Mutex<PersistedState>>,
}

impl CoordinatorDriver {
    fn active(&self) -> bool {
        self.boss.is_boss_principal(self.session_id)
            && self.task_state.lock().sessions.iter().any(|s| s.id == self.session_id && s.archived_at.is_none())
    }
}

impl crate::driver::DriverControl for CoordinatorDriver {
    fn prompt(&self, prompt: String) {
        if !self.active() {
            return;
        }
        self.inner.prompt(prompt);
    }

    fn prompt_with_attachments(
        &self,
        prompt: String,
        attachments: Vec<crate::model::MessageAttachment>,
    ) {
        if !self.active() {
            return;
        }
        self.inner.prompt_with_attachments(prompt, attachments);
    }

    fn prompt_with_gate(
        &self,
        prompt: String,
        attachments: Vec<crate::model::MessageAttachment>,
        gate: &crate::driver::EnqueueGate<'_>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.active(), "inactive coordinator");
        self.inner.prompt_with_gate(prompt, attachments, gate)
    }

    fn steer_with_gate(
        &self,
        prompt: String,
        gate: &crate::driver::EnqueueGate<'_>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.active(), "inactive coordinator");
        self.inner.steer_with_gate(prompt, gate)
    }

    fn supports_steer(&self) -> bool {
        self.inner.supports_steer()
    }

    fn agent_surface_delivery(&self) -> crate::driver::AgentSurfaceDelivery {
        self.inner.agent_surface_delivery()
    }

    fn supports_attachment_steer(&self, attachments: &[crate::model::MessageAttachment]) -> bool {
        self.inner.supports_attachment_steer(attachments)
    }

    fn steer_with_attachments(
        &self,
        prompt: String,
        attachments: Vec<crate::model::MessageAttachment>,
    ) {
        if self.active() {
            self.inner.steer_with_attachments(prompt, attachments);
        }
    }

    fn steer(&self, prompt: String) {
        if self.active() {
            self.inner.steer(prompt);
        }
    }

    fn cancel(&self) {
        // Cancellation is a deterministic human control — always allowed.
        self.inner.cancel();
    }

    fn begin_shutdown(&self) {
        self.inner.begin_shutdown();
    }

    fn cancel_computer_use(&self) {
        self.inner.cancel_computer_use();
    }

    fn computer_use_available(&self) -> bool {
        false
    }

    fn refresh_background_work(&self) {
        // Unqualified provider discovery may trigger autonomous activity.
    }

    fn stop_background_work(&self, key: crate::model::BackgroundWorkKey, control_id: String) {
        self.inner.stop_background_work(key, control_id);
    }

    fn respond(&self, request_id: String, option_id: String) {
        if self.active() {
            self.inner.respond(request_id, option_id);
        }
    }

    fn respond_user_input(&self, request_id: String, answers: Vec<crate::model::UserInputAnswer>) {
        if self.active() {
            self.inner.respond_user_input(request_id, answers);
        }
    }

    fn supports_user_input_actions(&self) -> bool {
        self.inner.supports_user_input_actions()
    }

    fn clarify_user_input(&self, request_id: String, content: String) {
        if self.active() {
            self.inner.clarify_user_input(request_id, content);
        }
    }

    fn cancel_user_input(&self, request_id: String) {
        self.inner.cancel_user_input(request_id);
    }

    fn goal(&self, operation: crate::model::GoalOperation) {
        if self.active() {
            self.inner.goal(operation);
        }
    }

    fn compact(&self) {
        if self.active() {
            self.inner.compact();
        }
    }

    fn delete_provider_session(&self) {
        self.inner.delete_provider_session();
    }

    fn run_computer_tool(&self, request: crate::computer_use::ComputerToolRequest) {
        // The coordinator never holds a computer-use grant — direct host
        // actions are employee work. Answer the request with a denial so
        // the kernel does not hang on it.
        self.inner.reject_computer_tool(
            request,
            "the boss delegates computer use to granted employees".into(),
        );
    }

    fn reject_computer_tool(
        &self,
        request: crate::computer_use::ComputerToolRequest,
        reason: String,
    ) {
        self.inner.reject_computer_tool(request, reason);
    }

    fn apply_options(&self, options: crate::driver::SessionOptions) -> bool {
        let _ = options;
        false
    }

    fn rollback(&self, turns: usize) -> anyhow::Result<Option<crate::model::ProviderResumeCursor>> {
        anyhow::ensure!(self.active(), "Boss session is fenced");
        self.inner.rollback(turns)
    }

    fn fork(&self, turns_to_remove: usize) -> anyhow::Result<crate::model::ProviderResumeCursor> {
        anyhow::ensure!(self.active(), "Boss session is fenced");
        self.inner.fork(turns_to_remove)
    }
}

impl WakuBackend {
    pub(super) fn coordinator_driver(&self, session_id: Uuid, inner: DriverHandle) -> DriverHandle {
        if !self.boss.is_boss_principal(session_id) {
            return inner;
        }
        DriverHandle::from_control(Arc::new(CoordinatorDriver {
            inner,
            session_id,
            boss: self.boss.clone(),
            task_state: self.task_state.clone(),
        }))
    }
}
