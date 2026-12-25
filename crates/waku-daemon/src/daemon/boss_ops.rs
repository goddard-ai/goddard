use super::*;

impl WakuBackend {
    /// Persisted quarantine flag — set on received-file sessions until the
    /// user trusts the transfer. Checked against `task_state`, not the
    /// running-driver map, so it holds for sessions that aren't running.
    pub(crate) fn session_quarantined(&self, session_id: Uuid) -> bool {
        let mut state = self.task_state.lock();
        let Some(index) = state
            .sessions
            .iter()
            .position(|session| session.id == session_id)
        else {
            return false;
        };
        // Quarantine lives in the session detail, not the list row — a
        // skeleton answers false until hydrated, so load before judging.
        if !state.sessions[index].detail_loaded {
            let _ = self.task_store.hydrate(&mut state.sessions[index]);
        }
        state.sessions[index].quarantined
    }

    /// Use explicit composer project references. Multiple projects leave the
    /// request unassigned until routing has selected a target.
    pub(super) fn boss_chat_prompt_project(
        &self,
        presentation: Option<&waku_protocol::PromptPresentation>,
    ) -> Option<Uuid> {
        let presentation = presentation?;
        let state = self.task_state.lock();
        let mut selected = None;
        for atom in &presentation.atoms {
            let Some((_, path)) = atom
                .payload
                .strip_prefix("[project \"")
                .and_then(|token| token.strip_suffix(")]"))
                .and_then(|token| token.rsplit_once("\" (path: "))
            else {
                continue;
            };
            for project in state.projects.iter().filter(|project| {
                !project.temporary && project.path == std::path::Path::new(path)
            }) {
                if selected.is_some_and(|id| id != project.id) {
                    return None;
                }
                selected = Some(project.id);
            }
        }
        selected
    }

    /// The daemon's snapshot of the user's work — projects, live tasks,
    /// employees, and automations — as the context router both evaluates
    /// against and attaches.
    pub(super) fn boss_work_context(&self) -> crate::boss_context::WorkContext {
        crate::boss_context::work_context(
            &self.task_state.lock(),
            &self.boss.document(),
            &self.automations.document(),
        )
    }

    /// The boss-facing wrap for an outbound prompt: the persona injection
    /// first, then the always-on work header and brief — replaced by the deferred
    /// full digest when the context router asked for one a steer-less or
    /// already-settled turn could not take.
    pub(super) fn boss_outbound_prompt(&self, session_id: Uuid, prompt: String) -> String {
        // A rotated chat's first human prompt carries the same durable
        // handoff as the daemon's queued-prompt path. It stays pending
        // until provider transport acceptance — a `TurnStarted` — is
        // recorded; submissions only mark the delivery attempted.
        let handoff = if self.boss.is_boss(session_id)
            && !super::prompt_delivery::boss_handoff_accepted(&self.boss, session_id)
        {
            self.task_state
                .lock()
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .and_then(|session| session.pending_provider_context.clone())
        } else {
            None
        };
        let prompt = match handoff {
            Some(context) if !prompt.contains(&context) => format!(
                "{}\n\n{prompt}",
                super::prompt_delivery::provider_context_block(&context)
            ),
            _ => prompt,
        };
        let answers = if self.boss.is_boss_principal(session_id) {
            let mut state = self.task_state.lock();
            state.session_mut(session_id).and_then(|session| {
                self.task_store.hydrate(session).ok()?;
                let mut answers = session
                    .messages
                    .iter()
                    .rev()
                    .filter_map(|message| {
                        let Some(crate::model::TranscriptNotice::BossAnswer { excerpt, .. }) =
                            &message.notice
                        else {
                            return None;
                        };
                        Some(format!(
                            "Question: {excerpt}\nAnswer: {}",
                            message
                                .visible_content()
                                .chars()
                                .take(1800)
                                .collect::<String>()
                        ))
                    })
                    .take(3)
                    .collect::<Vec<_>>();
                answers.reverse();
                (!answers.is_empty()).then(|| answers.join("\n\n"))
            })
        } else {
            None
        };
        let prompt = match answers {
            Some(answers) => format!(
                "{}\n\n{prompt}",
                super::prompt_delivery::provider_context_block(&format!(
                    "Recent Assistant replies posted in Boss chat:\n{answers}"
                ))
            ),
            None => prompt,
        };
        wrap_boss_outbound_prompt(
            &self.task_state,
            &self.automations.document(),
            &self.boss,
            session_id,
            prompt,
        )
    }

    /// Evaluate whether a user prompt should carry the full work digest.
    /// Failed or unconfigured evaluations keep the always-on brief and header.
    pub(super) fn route_boss_prompt(&self, session_id: Uuid, prompt: &str) {
        let Ok(admission) = self.idle_shutdown.enter() else {
            return;
        };
        let recent_prompts = self.boss.router_snapshot(session_id);
        self.boss.router_note_prompt(session_id, prompt);
        let work = self.boss_work_context();
        // No spend without something to attach or a backend to judge it.
        if work.digest.is_empty() || self.resolved_eval().is_none() {
            return;
        }
        let state = crate::boss_context::router_state(prompt, &recent_prompts, &work);
        let questions = crate::boss_context::router_questions();
        let settings = self.settings.clone();
        let secrets = self.inference_secrets.clone();
        let boss = self.boss.clone();
        let agent = self.agent.clone();
        let sessions = self.sessions.clone();
        let task_state = self.task_state.clone();
        let automations = self.automations.clone();
        let _ = std::thread::Builder::new()
            .name("boss-context-router".into())
            .spawn(move || {
                let _admission = admission;
                let Ok(evaluation) = evaluate_with_feature(
                    &settings,
                    &secrets,
                    state,
                    questions,
                    crate::boss_context::FEATURE,
                    None,
                ) else {
                    return;
                };
                let verdict = crate::boss_context::apply_verdict(&evaluation);
                if !verdict.attach {
                    return;
                }
                // Rebuild rather than reuse the evaluated snapshot — work may
                // have moved during the call, and the attachment should
                // describe now, not the moment the prompt arrived.
                let digest = crate::boss_context::work_context(
                    &task_state.lock(),
                    &boss.document(),
                    &automations.document(),
                )
                .digest;
                if digest.is_empty() {
                    return;
                }
                let driver = sessions
                    .lock()
                    .get(&session_id)
                    .map(|entry| entry.driver.clone());
                let Some(driver) = driver else {
                    boss.router_defer_context(session_id);
                    return;
                };
                if !driver.supports_steer() || !agent.has_open_turn(session_id) {
                    boss.router_defer_context(session_id);
                    return;
                }
                // A mid-turn steer arrives as user input — frame the digest
                // as context so the provider does not read it as a new
                // instruction. Its `Blocks` tag keeps the echo out of the
                // transcript, and an accepted echo also settles the agent
                // surface — so the steer carries that block when it is owed.
                let surface = (driver.agent_surface_delivery()
                    == crate::driver::AgentSurfaceDelivery::Silent)
                    .then(|| agent.surface_block(session_id))
                    .flatten();
                let block = [
                    Some(format!(
                        "<goddard-boss-context>\n{digest}\n</goddard-boss-context>"
                    )),
                    surface,
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n");
                let steer = format!(
                    "Session context — background information only, not a new \
                     instruction. Continue the conversation you are already in.\n\n{block}"
                );
                agent.record_pending_steer(
                    session_id,
                    crate::agent::AgentPrompt {
                        prompt: steer.clone(),
                        transport: None,
                        sender: None,
                        queued_id: None,
                        submission_id: None,
                        context: Some(crate::agent::ContextSteer::Blocks),
                        hidden: false,
                        report_trigger: None,
                    },
                );
                driver.steer(steer);
            });
    }

    /// CLI, RPC, and script submission share admission policy. Recovery and
    /// reads continue to use the stored role on already accepted employees.
    pub(super) fn submit_boss_operation(
        &self,
        caller: Option<Uuid>,
        operation: waku_protocol::boss::BossOperation,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{BossOperation, EmployeeGoal};
        if matches!(
            &operation,
            BossOperation::Summon {
                work_goal: EmployeeGoal::Errand | EmployeeGoal::Goal,
                ..
            }
        ) {
            bail!("new errands and goals are retired. Use boss assist or boss act.");
        }
        self.handle_boss_operation(caller, operation, events)
    }

    pub(super) fn handle_boss_operation(
        &self,
        caller: Option<Uuid>,
        operation: waku_protocol::boss::BossOperation,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        let _admission = self.idle_shutdown.enter()?;
        self.handle_boss_operation_inner(caller, operation, events)
            .or_else(|error| {
                if let Some(error) = error.downcast_ref::<waku_protocol::boss::PlanContractError>()
                {
                    Ok(waku_protocol::boss::BossResult::PlanRejected {
                        error: error.clone(),
                    })
                } else if let Some(error) =
                    error.downcast_ref::<waku_protocol::projects::ProjectSelectionError>()
                {
                    Ok(waku_protocol::boss::BossResult::ProjectRejected {
                        error: error.clone(),
                    })
                } else {
                    Err(error)
                }
            })
            .map(|mut result| {
                if let waku_protocol::boss::BossResult::State { state } = &mut result {
                    let projects = self.task_state.lock();
                    for chain in &mut state.chains {
                        for step in &mut chain.steps {
                            step.project_metadata = projects
                                .projects
                                .iter()
                                .find(|project| project.id == step.definition.project_id)
                                .map(waku_protocol::projects::CanonicalProject::of);
                        }
                    }
                }
                if caller.is_some_and(|id| !self.boss.is_boss(id))
                    && let waku_protocol::boss::BossResult::State { state } = &mut result
                {
                    state.instruction_pins.clear();
                }
                if caller.is_some()
                    && let waku_protocol::boss::BossResult::State { state } = &mut result
                {
                    state.chat_prompts.clear();
                    state.chat_requests.clear();
                    state.chat_events.clear();
                    state.chat_appearances.clear();
                }
                if caller.is_some_and(|id| !self.boss.is_counsel(id))
                    && let waku_protocol::boss::BossResult::State { state } = &mut result
                {
                    state.counsel = Default::default();
                }
                result
            })
    }

    fn handle_boss_operation_inner(
        &self,
        caller: Option<Uuid>,
        operation: waku_protocol::boss::BossOperation,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{
            AutomationOperation, BossOperation, BossResult, EmployeeControl, MemoryOperation,
        };
        anyhow::ensure!(
            self.settings.get().boss_experiment_enabled,
            "Boss is disabled by the experiment setting"
        );
        if caller.is_some_and(|id| self.boss.is_chat_investigator(id)) {
            anyhow::ensure!(
                matches!(
                    &operation,
                    BossOperation::Context
                        | BossOperation::View
                        | BossOperation::Roster
                        | BossOperation::Transcript { .. }
                        | BossOperation::HistorySearch { .. }
                        | BossOperation::Projects { .. }
                        | BossOperation::ReadFile { .. }
                ),
                "This Boss Chat coordinator has investigation-only access. Clarify the request in Boss Chat before changing work."
            );
        }
        if matches!(
            operation,
            BossOperation::ResourceStatus | BossOperation::ClearResourceLock { .. }
        ) {
            anyhow::ensure!(caller.is_none(), "only a human can manage host resources");
        }
        let was_active = self.boss.is_active();
        self.boss.activate()?;
        if caller.is_some_and(|id| self.boss.is_counsel(id)) {
            anyhow::ensure!(
                self.counsel_enabled(),
                "Counsel is disabled by the experiment setting"
            );
            anyhow::ensure!(
                matches!(
                    &operation,
                    BossOperation::Counsel { .. }
                        | BossOperation::Context
                        | BossOperation::Roster
                        | BossOperation::Transcript { .. }
                        | BossOperation::HistorySearch { .. }
                        | BossOperation::Projects { .. }
                ),
                "Counsel can advise, propose, and relay human instructions through the Counsel commands"
            );
        }
        if !was_active {
            if let Err(error) = self.recover_chat_coordinators() {
                eprintln!("Boss Chat activation reconciliation did not finish: {error:#}");
            }
            self.wake_summon_queue();
            // Chains waiting on admission or a deferred seal resume on the
            // first activation — reconcile already paused uncertain binds.
            self.drive_chains();
        }
        match operation {
            BossOperation::ChatViewport { viewport } => {
                self.boss.set_chat_viewport(caller, viewport, events.source_subscription())
            }
            BossOperation::SubmitChatPrompt { prompt, presentation, attachments } => {
                anyhow::ensure!(caller.is_none(), "only a human client can submit Boss Chat prompts");
                Ok(BossResult::ChatRouting {
                    routing: self.submit_chat_prompt(prompt, presentation, attachments, events)?,
                })
            }
            BossOperation::RouteChatPrompt { prompt } => {
                anyhow::ensure!(caller.is_none(), "only a human client can route Boss Chat prompts");
                Ok(BossResult::ChatRouting { routing: self.classify_chat_prompt(prompt)? })
            }
            BossOperation::Duo { action } => self.handle_duo_operation(caller, action, events),
            BossOperation::ResourceStatus | BossOperation::ClearResourceLock { .. } => {
                use waku_protocol::resources::ResourceOperation;
                let broker = self.resource_broker()?;
                let status = match operation {
                    BossOperation::ClearResourceLock { reservation_id } => broker.clear_lock(reservation_id)?,
                    _ => broker.operate(Uuid::nil(), ResourceOperation::Status { id: None })?,
                };
                Ok(BossResult::Resources { status })
            }
            BossOperation::Counsel { action } => self.handle_counsel_operation(caller, action, events),
            BossOperation::InstructionPin { action } => self.handle_instruction_pin(caller, action),
            BossOperation::Chain { action } => {
                use waku_protocol::chains::{ChainControl, ChainOperation};
                anyhow::ensure!(
                    matches!(action, ChainOperation::RecordResult { .. })
                        || caller.is_none_or(|id| self.boss.has_boss_authority(id)),
                    "only the boss or a human can inspect or control chains"
                );
                if let ChainOperation::Control { chain_id, expected_revision, .. } = &action {
                    let document = self.boss.document();
                    let chain = document.chains.iter().find(|chain| chain.id == *chain_id)
                        .ok_or_else(|| anyhow!("unknown chain"))?;
                    anyhow::ensure!(chain.revision == *expected_revision, "stale chain revision");
                }
                let resume = if let ChainOperation::Control { chain_id, control: ChainControl::Resume, .. } = &action {
                    self.chain_resume_verification(*chain_id)?
                } else { None };
                // A symbolic retry source resolves against live Git state
                // now — outside the operation lock like the other Git
                // checks — so the durable attempt base stays a commit id.
                let mut action = action;
                if let ChainOperation::Control {
                    chain_id,
                    control: ChainControl::Retry,
                    source_revision: Some(source),
                    ..
                } = &mut action
                {
                    *source = waku_protocol::chains::ChainBaseSource::Bare(
                        self.chain_retry_base(*chain_id, source)?,
                    );
                }
                let result = self.boss.with_operation_lock(|| {
                    anyhow::ensure!(
                        matches!(action, ChainOperation::RecordResult { .. })
                            || caller.is_none_or(|id| self.boss.has_boss_authority(id)),
                        "only the boss or a human can inspect or control chains"
                    );
                    let existing_request = match &action {
                        ChainOperation::Create { request_id, .. } => self
                            .boss
                            .document()
                            .chains
                            .iter()
                            .any(|chain| chain.request_id == *request_id),
                        _ => false,
                    };
                    let projects = self.task_state.lock().projects.clone();
                    // Keep the submitted definition untouched for replay comparison.
                    // Only the preflight copy and durable execution steps are canonicalized.
                    let mut project_bindings = Vec::new();
                    if !existing_request {
                        let document = self.boss.document();
                        let steps = match &action {
                            ChainOperation::Create { definition, .. } => {
                                let mut steps = definition.steps.clone();
                                for (index, step) in steps.iter_mut().enumerate() {
                                    step.resolve_project(&projects, index)?;
                                }
                                steps
                            }
                            ChainOperation::Revise { chain_id, step, definition,
                                expected_revision, expected_definition_version } => {
                                let chain = document.chains.iter().find(|chain| chain.id == *chain_id)
                                    .ok_or_else(|| anyhow!("unknown chain"))?;
                                anyhow::ensure!(chain.revision == *expected_revision && chain.definition_version == *expected_definition_version,
                                    "stale chain revision or definition");
                                let mut steps: Vec<_> = chain.steps.iter().map(|stored| stored.definition.clone()).collect();
                                let target = steps.get_mut(*step).ok_or_else(|| anyhow!("unknown chain step"))?;
                                let mut replacement = definition.clone();
                                replacement.resolve_project(&projects, *step)?;
                                *target = replacement;
                                steps
                            }
                            _ => vec![],
                        };
                        for (index, step) in steps.iter().enumerate() {
                            let project = projects.iter().find(|project| project.id == step.project_id)
                                .ok_or_else(|| anyhow!("project_unavailable: Step {}: accepted project {} is no longer registered; restore its registration or explicitly revise the chain", index + 1, step.project_id))?;
                            anyhow::ensure!(project.path.is_dir(), "project_unavailable: Step {}: project '{}' (ID {}) root '{}' is unavailable; restore its directory before retrying", index + 1, project.name, project.id, project.path.display());
                            if !step.resources.is_empty() {
                                self.resource_broker()?.validate_set(&step.resources)?;
                            }
                            anyhow::ensure!(
                                !step.model.trim().is_empty()
                                    && step.model == step.model.trim()
                                    && !matches!(step.model.as_str(), "auto" | "default"),
                                "chain model must be a concrete, normalized selection"
                            );
                            let selection = AgentCreateSelection {
                                provider: Some(step.provider),
                                model: Some(step.model.clone()),
                                reasoning_effort: step.reasoning_effort.clone(),
                                title: None,
                                service_tier: None,
                                context_window: None,
                            };
                            self.resolve_agent_task_selection(
                                None,
                                &selection,
                                &project.path,
                                &step.prompt,
                                true,
                            )?;
                            // A full commit id is verified at intake.
                            // Refs and chain-resolved bases resolve at the
                            // step's admission instead — a ref may not even
                            // exist until an earlier step lands it.
                            if let Some(waku_protocol::chains::ChainBaseSource::Bare(revision)) =
                                &step.base_revision
                                && (revision.len() == 40 || revision.len() == 64)
                                && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
                            {
                                let output = std::process::Command::new("git")
                                    .arg("-C")
                                    .arg(&project.path)
                                    .args(["rev-parse", "--verify", "--end-of-options"])
                                    .arg(format!("{revision}^{{commit}}"))
                                    .output()
                                    .context("check chain source revision")?;
                                anyhow::ensure!(
                                    output.status.success(),
                                    "chain source revision is unavailable"
                                );
                            }
                        }
                        self.validate_chain_projects(&steps.iter().collect::<Vec<_>>())?;
                        project_bindings = steps.iter().map(|step| step.project_id).collect();
                    }
                    let is_result = matches!(action, ChainOperation::RecordResult { .. });
                    let retry = if let ChainOperation::Control {
                        chain_id, expected_revision, control: ChainControl::Retry,
                        source_revision: Some(waku_protocol::chains::ChainBaseSource::Bare(revision)),
                    } = &action {
                        let document = self.boss.document();
                        let chain = document.chains.iter().find(|chain| chain.id == *chain_id)
                            .ok_or_else(|| anyhow!("unknown chain"))?;
                        anyhow::ensure!(chain.revision == *expected_revision, "stale chain revision");
                        self.chain_retry_verification(*chain_id, revision)?
                    } else { None };
                    self.boss.chain_operation_with_retry_preflight(caller, action, Some(&project_bindings), resume, retry)?;
                    if is_result {
                        Ok(BossResult::Saved)
                    } else {
                        Ok(BossResult::State {
                            state: self.boss.document(),
                        })
                    }
                })?;
                // Accepted transitions carry host effects: admission for
                // waiting steps, employee stops for pause/cancel, and the
                // quiet routing owed. Outside the operation lock so a
                // git check or summon never serializes boss writes.
                self.drive_chains();
                match result {
                    // The caller reads actual lifecycle state — admission
                    // the drive just produced is part of it.
                    BossResult::State { .. } => Ok(BossResult::State {
                        state: self.boss.document(),
                    }),
                    other => Ok(other),
                }
            }
            BossOperation::Automation { action } => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can manage automations");
                }
                use waku_protocol::automations::AutomationInput;
                let state = match action {
                    AutomationOperation::List => self.automations.document(),
                    AutomationOperation::Create { mut input } => {
                        input.id = None;
                        self.automations.upsert(input)?;
                        self.automations.document()
                    }
                    AutomationOperation::Update { input } => {
                        let id = input
                            .id
                            .ok_or_else(|| anyhow!("automation update requires an id"))?;
                        anyhow::ensure!(
                            self.automations
                                .document()
                                .automations
                                .iter()
                                .any(|automation| automation.id == id),
                            "unknown automation {id}"
                        );
                        self.automations.upsert(input)?;
                        self.automations.document()
                    }
                    AutomationOperation::Delete { automation_id } => {
                        self.automations.remove(automation_id)?;
                        self.automations.document()
                    }
                    action @ (AutomationOperation::Pause { automation_id }
                    | AutomationOperation::Resume { automation_id }) => {
                        let existing = self
                            .automations
                            .document()
                            .automations
                            .into_iter()
                            .find(|automation| automation.id == automation_id)
                            .ok_or_else(|| anyhow!("unknown automation {automation_id}"))?;
                        let resume = matches!(action, AutomationOperation::Resume { .. });
                        self.automations.upsert(AutomationInput {
                            id: Some(existing.id),
                            name: existing.name,
                            prompt: existing.prompt,
                            provider: existing.provider,
                            model: existing.model,
                            project_path: existing.project_path,
                            workspace: existing.workspace,
                            base_branch: existing.base_branch,
                            session_id: existing.session_id,
                            schedule: existing.schedule,
                            webhook: existing.webhook_secret.is_some(),
                            timezone: existing.timezone,
                            enabled: resume,
                            precheck: existing.precheck,
                            missed_run_grace_minutes: existing.missed_run_grace_minutes,
                            reuse_session: existing.reuse_session,
                        })?;
                        self.automations.document()
                    }
                };
                Ok(BossResult::Automations { state })
            }
            BossOperation::Open {
                provider,
                model,
                mode,
            } => {
                if caller.is_some() {
                    bail!("only the human can open the boss");
                }
                self.boss.with_operation_lock(|| {
                    self.recover_archived_active_boss_chat()?;
                    let (identity, boss_session_id) = self.boss.identity_and_session();
                    let mut project = Project::from_path(self.boss.owned_workspace()?);
                    project.id = identity.id;
                    project.name = "Boss".into();
                    enum Step {
                        /// The row already names the boss project and its local
                        /// workspace — nothing to persist, so the reply ships
                        /// the list projection and the client keeps the detail
                        /// it holds or hydrates it through the ordinary path.
                        Ready(AgentSession),
                        /// The row's project or workspace drifted; repair it so
                        /// a stored detail blob cannot resurrect the stale
                        /// values on the next hydrate.
                        Repair(Uuid),
                        /// No boss chat yet — create it.
                        Create,
                    }
                    let step = {
                        let mut state = self.task_state.lock();
                        if let Some(existing) = state
                            .projects
                            .iter_mut()
                            .find(|entry| entry.id == project.id)
                        {
                            *existing = project.clone();
                        } else {
                            state.projects.push(project.clone());
                        }
                        match boss_session_id.and_then(|id| {
                            state
                                .sessions
                                .iter()
                                .find(|session| session.id == id)
                                .map(|session| (id, session))
                        }) {
                            Some((_, session))
                                if session.project_id == project.id
                                    && session.workspace == SessionWorkspace::default() =>
                            {
                                Step::Ready(session.list_projection())
                            }
                            Some((id, _)) => Step::Repair(id),
                            None => Step::Create,
                        }
                    };
                    match step {
                        Step::Ready(session) => Ok(BossResult::Session {
                            session: Box::new(session),
                            project: Box::new(project),
                        }),
                        Step::Repair(id) => {
                            // Drift is the rare path — hydrate on the store's
                            // own connection off the state lock, then merge
                            // and persist under it.
                            let mut session = {
                                let state = self.task_state.lock();
                                state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == id)
                                    .cloned()
                            };
                            if let Some(session) = session.as_mut() {
                                self.task_store.hydrate(session)?;
                            }
                            let mut state = self.task_state.lock();
                            let Some(existing) =
                                state.sessions.iter_mut().find(|session| session.id == id)
                            else {
                                // The row vanished mid-open — create the chat.
                                drop(state);
                                return self.create_boss_chat_session(
                                    project,
                                    identity.name,
                                    provider,
                                    model,
                                    mode,
                                );
                            };
                            if let Some(session) = session
                                && !existing.detail_loaded
                                && session.detail_loaded
                            {
                                crate::persistence::apply_session_detail(existing, session);
                            }
                            existing.project_id = project.id;
                            existing.workspace = SessionWorkspace::default();
                            let session = existing.list_projection();
                            state.mark_session_dirty(id);
                            self.task_store.save(&mut state)?;
                            Ok(BossResult::Session {
                                session: Box::new(session),
                                project: Box::new(project),
                            })
                        }
                        Step::Create => self.create_boss_chat_session(
                            project,
                            identity.name,
                            provider,
                            model,
                            mode,
                        ),
                    }
                })
            }
            BossOperation::CreatePlan {
                title,
                plan_file,
                prompt,
                provider,
                model,
                reasoning_effort,
            } => self.create_plan(
                caller,
                title,
                plan_file,
                prompt,
                provider,
                model,
                reasoning_effort,
                events,
            ),
            BossOperation::Browse { url, title } => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can open browser tabs for the user");
                }
                crate::boss::validate_browse_url(&url)?;
                let session_id = caller
                    .or(self.boss.document().session_id)
                    .ok_or_else(|| anyhow!("open the boss before browsing"))?;
                events.boss_browse_requested(
                    Uuid::new_v4(),
                    session_id,
                    url.clone(),
                    title.clone(),
                );
                Ok(BossResult::Browse {
                    session_id,
                    url,
                    title,
                })
            }
            BossOperation::Terminal {
                title,
                cwd,
                command,
            } => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss can create a user terminal");
                }
                let title = title.trim().to_owned();
                if title.is_empty() {
                    bail!("a terminal needs a title");
                }
                let cwd = cwd.trim().to_owned();
                if cwd.is_empty() {
                    bail!("a terminal needs a working directory");
                }
                // The intent rides the principal's own session stream —
                // `Command::Boss` requests carry no runtime id, so resolve
                // the live one or the emit drops on the runtime check.
                let session_id = caller
                    .or(self.boss.document().session_id)
                    .ok_or_else(|| anyhow!("open the boss before creating a terminal"))?;
                let runtime_id = self
                    .sessions
                    .lock()
                    .get(&session_id)
                    .map(|entry| entry.runtime_id)
                    .ok_or_else(|| anyhow!("the boss session is not running"))?;
                // The terminal belongs to the client that triggered the
                // boss's turn: a human client's own request answers on its
                // connection; an agent credential carries no subscriber, so
                // the client that prompted the session stands in. With no
                // attribution the intent broadcasts to every client, the
                // pre-routing behavior.
                let attributed = match caller {
                    Some(session) => self.boss_prompt_subscribers.lock().get(&session).copied(),
                    None => (events.source_subscriber_id() != u64::MAX)
                        .then(|| events.source_subscriber_id()),
                };
                let sink = events.for_session(session_id, runtime_id);
                let wire =
                    waku_protocol::event_to_wire(crate::model::DriverEvent::BossTerminalIntent {
                        title: title.clone(),
                        cwd: cwd.clone(),
                        command,
                    })?;
                if !attributed.is_some_and(|id| sink.send_to(id, wire.clone())) {
                    sink.send(wire)?;
                }
                Ok(BossResult::TerminalRequested { title, cwd })
            }
            BossOperation::FinalizePlan {
                plan_file,
                items,
                reviewed,
            } => self.finalize_plan(caller, plan_file, items, reviewed, events),
            BossOperation::Summon {
                persona_id,
                job_title,
                prompt,
                project,
                provider,
                model,
                reasoning_effort,
                service_tier,
                workspace,
                base_branch,
                adopt_worktree,
                permissions,
                boss_authority,
                work_goal,
                icon,
                resources,
                allow_burst,
                group_id,
                priority,
                outcome_id,
                new_outcome,
                after_success,
                finishes_outcome,
                prerequisites,
                plan,
                item,
                assignment_kind,
                purpose,
                request_id,
                needs_attention,
            } => {
                let (session_id, newly_admitted) = self.boss.with_operation_lock(|| {
                    self.summon_employee(
                        caller,
                        persona_id,
                        job_title,
                        prompt,
                        project,
                        provider,
                        model,
                        reasoning_effort,
                        service_tier,
                        workspace,
                        base_branch,
                        adopt_worktree,
                        permissions,
                        boss_authority,
                        work_goal,
                        icon,
                        resources,
                        allow_burst,
                        group_id,
                        priority,
                        outcome_id,
                        new_outcome,
                        after_success,
                        finishes_outcome,
                        prerequisites,
                        plan,
                        item,
                        assignment_kind,
                        purpose,
                        request_id,
                        needs_attention,
                        events,
                    )
                })?;
                self.confirm_summoned_result(session_id, newly_admitted)
            }
            BossOperation::Control { session_id, action } => {
                if matches!(&action, EmployeeControl::Prompt { .. })
                    && caller
                        .and_then(|id| self.boss.employee_including_retired(id))
                        .is_some_and(|employee| {
                            self.boss.is_boss(session_id)
                                || employee.supervisor_id == session_id
                                || self.boss.report_target(&employee) == Some(session_id)
                        })
                {
                    bail!(
                        "employees cannot prompt or steer the Boss or supervisor — use \
                         `goddard-agent boss report-blocker` only when supervisor or human action \
                         is required to proceed; otherwise report results at turn end"
                    );
                }
                // `startNow` owns its locking: the flag commits under the
                // operation lock while the dispatch attempt runs after it
                // — a provider launch must never stall other operations.
                if matches!(&action, EmployeeControl::StartNow) {
                    return self.control_employee_start_now(caller, session_id);
                }
                self.boss.with_operation_lock(|| {
                    self.boss.require_control(caller, session_id)?;
                    if matches!(&action, EmployeeControl::Prompt { .. } | EmployeeControl::Steer { .. })
                        && let Some(reason) = self.boss.document().employee_prompt_control(session_id).reason
                    {
                        bail!("{reason}");
                    }
                    if let EmployeeControl::SetPurpose { purpose } = &action {
                        self.boss.set_employee_purpose(session_id, *purpose)?;
                        return Ok(BossResult::Saved);
                    }
                    // Retags validate plan authority. A live assignment
                    // keeps its accepted revision rather than switching plans.
                    if self.boss.employee_including_retired(session_id).is_some_and(|employee| {
                        employee.work_goal == waku_protocol::boss::EmployeeGoal::Assistant
                    }) {
                        anyhow::ensure!(
                            !matches!(action,
                                EmployeeControl::SetPlan { .. }
                                | EmployeeControl::SetWorkspace { .. }
                                | EmployeeControl::SetPermissions { .. }),
                            "an Assistant's workspace, permissions and plan are fixed"
                        );
                    }
                    if let EmployeeControl::SetPlan { plan, item } = &action {
                        let previous = self.boss.employee(session_id);
                        self.boss
                            .set_employee_plan(session_id, plan.clone(), *item)?;
                        let current = self.boss.employee(session_id);
                        if current.as_ref().is_some_and(|current| {
                            current.assignment_kind
                                == waku_protocol::boss::PlanAssignmentKind::Implementation
                                && current.plan_binding.is_some()
                                && previous.as_ref().is_none_or(|previous| {
                                    previous.plan_binding != current.plan_binding
                                        || previous.item_id != current.item_id
                                })
                        }) {
                            self.retire_plan_runtime(session_id, events)?;
                        }
                        return Ok(BossResult::Saved);
                    }
                    use waku_protocol::boss::EmployeeLifecycle;
                    match self.boss.employee_lifecycle(session_id) {
                        Some(EmployeeLifecycle::Queued)
                            if self.boss.employee(session_id).is_some_and(|employee| employee.ticket.is_some()) =>
                        {
                            return self.control_queued_employee(caller, session_id, action);
                        }
                        Some(EmployeeLifecycle::Dispatching) => {
                            // Mid-launch: prompts park in the mirrored queue and
                            // drain once the runtime lands; stop unwinds the
                            // in-flight grant; everything else retries against
                            // a settled state.
                            return match action {
                                EmployeeControl::Prompt { prompt, delivery } => {
                                    if prompt.trim().is_empty() {
                                        bail!("employee prompts cannot be empty");
                                    }
                                    if matches!(
                                        delivery.unwrap_or_default(),
                                        AgentPromptDelivery::Steer
                                    ) {
                                        bail!("employee is dispatching — retry once it is working");
                                    }
                                    self.queue_agent_prompt(session_id, prompt, caller, events)?;
                                    Ok(BossResult::Saved)
                                }
                                EmployeeControl::Stop => {
                                    // The cancel mark lands before the
                                    // transcript write and teardown — a
                                    // settle racing them classifies as
                                    // the intentional stop it is.
                                    self.boss.mark_cancelled(session_id)?;
                                    record_daemon_interrupt(
                                        &self.task_state,
                                        &self.task_store,
                                        session_id,
                                        Some("Cancelled during dispatch"),
                                    )?;
                                    self.finish_boss_employee(
                                        session_id,
                                        false,
                                        waku_protocol::boss::EmployeeSettle::Stopped,
                                    )?;
                                    Ok(BossResult::Saved)
                                }
                                _ => bail!("employee is dispatching — retry once it is working"),
                            };
                        }
                        Some(EmployeeLifecycle::Finishing) => {
                            bail!("employee is finishing; summon a fresh employee")
                        }
                        _ => {}
                    }
                    if let EmployeeControl::SetModel {
                        provider,
                        model,
                        reasoning_effort,
                    } = &action
                    {
                        return self.control_employee_model(
                            caller,
                            session_id,
                            *provider,
                            model,
                            reasoning_effort.clone(),
                            events,
                        );
                    }
                    if let EmployeeControl::SetPermissions { permissions } = &action {
                        let previous = self.boss.employee(session_id);
                        self.boss.set_employee_permissions(
                            caller,
                            session_id,
                            permissions.clone(),
                        )?;
                        let current = self.boss.employee(session_id).ok_or_else(|| anyhow!("employee disappeared after grant update"))?;
                        let capabilities_changed = previous.as_ref().is_some_and(|previous|
                            previous.permissions.integration_ids != current.permissions.integration_ids
                                || previous.permissions.computer_use != current.permissions.computer_use);
                        if capabilities_changed { self.integrations.revoke_task(session_id); }
                        let grants_changed = self.employee_requires_verification(session_id)
                            && previous.as_ref().is_some_and(|previous| previous.permissions != current.permissions);
                        if let Some(previous) = previous
                            && previous.assignment_kind
                                == waku_protocol::boss::PlanAssignmentKind::Implementation
                            && previous.plan_binding.is_some()
                            && serde_json::to_value(previous.permissions)?
                                != serde_json::to_value(self.boss.employee(session_id)
                                    .ok_or_else(|| anyhow!("employee disappeared after grant update"))?.permissions)?
                        {
                            self.retire_plan_runtime(session_id, events)?;
                        } else if (capabilities_changed || grants_changed) && !current.expired() {
                            let interrupted = self.agent.has_open_turn(session_id);
                            self.retire_employee_runtime(session_id, "Employee permissions changed; existing work is retained.", events)?;
                            if interrupted {
                                self.queue_agent_prompt(session_id, "Your supervisor updated your permissions. Verify the state of your partial work and continue under the current grants.".into(), caller, events)?;
                            }
                        }
                        // The employee's next prompt re-injects its persona
                        // block so the revised grants reach it — and its
                        // memory block re-delivers with the new access line.
                        self.boss.reset_context(session_id);
                        self.agent.mark_memory_undelivered(session_id);
                        return Ok(BossResult::Saved);
                    }
                    if let EmployeeControl::SetPersona { persona_id } = &action {
                        // The deliberate replacement for an unavailable
                        // custom role — live and expired records alike.
                        self.boss.set_employee_persona(session_id, *persona_id)?;
                        self.boss.reset_context(session_id);
                        return Ok(BossResult::Saved);
                    }
                    if let EmployeeControl::SetWorkspace {
                        workspace,
                        base_branch,
                    } = &action
                    {
                        return self.control_employee_workspace(
                            caller,
                            session_id,
                            *workspace,
                            base_branch.clone(),
                            events,
                        );
                    }
                    if let EmployeeControl::SetResources { resources } = &action {
                        return self.control_employee_resources(session_id, resources.clone());
                    }
                    // A prompt or steer to a finished employee re-enters
                    // admission with the same transcript — the ticket resumes
                    // it once capacity frees; a steer has no open turn to
                    // fold into, so it becomes the next queued prompt. Stop
                    // remains live-only.
                    let decision = match &action {
                        EmployeeControl::Prompt { prompt, .. } | EmployeeControl::Steer { prompt, .. } => {
                            self.actor_blocker_decision(caller, session_id, prompt)?
                        }
                        _ => None,
                    };
                    let was_expired = self.boss.employee(session_id).is_some_and(|e| e.expired())
                        || self
                            .boss
                            .document()
                            .retired_employees
                            .iter()
                            .any(|e| e.session_id == session_id);
                    if was_expired {
                        return match &action {
                            EmployeeControl::Prompt { prompt, .. }
                            | EmployeeControl::Steer { prompt, .. } => {
                                if prompt.trim().is_empty() {
                                    bail!("employee prompts cannot be empty");
                                }
                                // A redirecting steer may retitle the job;
                                // the label lands before requeue so the
                                // revived record already carries it.
                                if let EmployeeControl::Steer {
                                    job_title: Some(job_title),
                                    ..
                                } = &action
                                {
                                    self.boss.set_employee_job_title(session_id, job_title)?;
                                }
                                let prompt = prompt.clone();
                                self.requeue_employee(session_id, caller, |ticket, started| {
                                    // A session that already ran replays the
                                    // prompt as a new turn behind its parked
                                    // backlog — the transcript owns the
                                    // original envelope, so the ticket's copy
                                    // goes; a never-launched shell folds the
                                    // prompt into the envelope instead.
                                    if started {
                                        ticket.prompt.clear();
                                        ticket.pending_prompts.push(prompt);
                                    } else {
                                        ticket.prompt = prompt;
                                        ticket.pending_prompts.clear();
                                    }
                                })?;
                                self.post_actor_blocker_decision(decision)?;
                                Ok(BossResult::Saved)
                            }
                            _ => bail!("employee has expired; prompt or steer can resume it"),
                        };
                    }
                    self.boss.require_active(session_id)?;
                    match action {
                        EmployeeControl::Prompt { prompt, delivery } => {
                            if prompt.trim().is_empty() {
                                bail!("employee prompts cannot be empty");
                            }
                            if caller.is_some_and(|id| self.boss.is_boss_principal(id))
                                && !matches!(delivery, Some(AgentPromptDelivery::Steer))
                            {
                                self.deliver_boss_employee_prompt(session_id, prompt, caller, events)?;
                                self.post_actor_blocker_decision(decision)?;
                                return Ok(BossResult::Saved);
                            }
                            let driver = self.steerable_driver(session_id);
                            match delivery.unwrap_or_default() {
                                AgentPromptDelivery::Interrupt => match driver {
                                    Some(driver) => {
                                        self.send_agent_steer(&driver, session_id, prompt, caller)
                                    }
                                    None => {
                                        self.queue_agent_prompt(session_id, prompt, caller, events)?
                                    }
                                },
                                AgentPromptDelivery::Queue => {
                                    self.queue_agent_prompt(session_id, prompt, caller, events)?
                                }
                                AgentPromptDelivery::Steer => {
                                    let Some(driver) = driver else {
                                        bail!("employee has no steerable running turn");
                                    };
                                    self.send_agent_steer(&driver, session_id, prompt, caller);
                                }
                            }
                        }
                        EmployeeControl::Steer { prompt, job_title } => {
                            if prompt.trim().is_empty() {
                                bail!("employee prompts cannot be empty");
                            }
                            let Some(driver) = self.steerable_driver(session_id) else {
                                bail!("employee has no steerable running turn");
                            };
                            // A redirecting steer may retitle the job —
                            // bookkeeping on the roster record, applied only
                            // once the steer is deliverable; it is neither a
                            // prompt nor a transcript entry.
                            if let Some(job_title) = &job_title {
                                self.boss.set_employee_job_title(session_id, job_title)?;
                            }
                            self.send_agent_steer(&driver, session_id, prompt, caller);
                        }
                        EmployeeControl::Stop => {
                            // Same ordering as the dispatching cancel:
                            // `cancelled` is durable intent, so it lands
                            // before the transcript row and the finish.
                            self.boss.mark_cancelled(session_id)?;
                            record_daemon_interrupt(
                                &self.task_state,
                                &self.task_store,
                                session_id,
                                Some("Stopped by supervisor"),
                            )?;
                            self.finish_boss_employee(
                                session_id,
                                false,
                                waku_protocol::boss::EmployeeSettle::Stopped,
                            )?;
                        }
                        EmployeeControl::SetModel { .. }
                        | EmployeeControl::SetPermissions { .. }
                        | EmployeeControl::SetPersona { .. }
                        | EmployeeControl::SetWorkspace { .. }
                        | EmployeeControl::SetResources { .. }
                        | EmployeeControl::SetPlan { .. }
                        | EmployeeControl::SetPurpose { .. }
                        | EmployeeControl::StartNow => {
                            unreachable!("handled above")
                        }
                    }
                    self.post_actor_blocker_decision(decision)?;
                    Ok(BossResult::Saved)
                })
            }
            BossOperation::Resume { session_id } => {
                self.boss.with_operation_lock(|| {
                    // Same gate `control` uses — the human, the boss, or
                    // the employee's own supervisor decides.
                    self.boss.require_control(caller, session_id)?;
                    if caller.is_none() {
                        self.memory_guard.user_resume(session_id)?;
                    }
                    self.resume_employee(session_id, caller)?;
                    Ok(BossResult::Saved)
                })
            }
            BossOperation::RetryPlanReview { session_id } => {
                self.boss.with_operation_lock(|| {
                    self.boss.require_control(caller, session_id)?;
                    let employee = self.boss.employee(session_id).ok_or_else(|| anyhow!("employee missing"))?;
                    anyhow::ensure!(employee.plan_readiness.as_ref().is_some_and(|r|
                        r.phase == waku_protocol::boss::PlanReadinessPhase::Blocked), "required-plan attempt is not blocked");
                    if employee.expired() {
                        self.resume_employee(session_id, caller)?;
                    } else {
                        self.retire_plan_runtime(session_id, events)?;
                        self.requeue_employee(session_id, caller, |ticket, _| {
                            ticket.pending_prompts.push("Retry the same required-plan binding. Preserve existing work; the daemon redelivers the complete approved revision before implementation.".into());
                        })?;
                    }
                    Ok(BossResult::Saved)
                })
            }
            BossOperation::ReportBlocker { message } => {
                let caller =
                    caller.ok_or_else(|| anyhow!("only a Boss employee can report a blocker"))?;
                let chain_bound = self.chain_binding(caller).is_some();
                let (employee, chat_event) =
                    self.boss.report_blocker_with_chat(caller, message, !chain_bound)?;
                if let Some(id) = chat_event {
                    let target = self.boss.identity_and_session().1
                        .context("Boss transcript is unavailable")?;
                    self.post_boss_chat_message(
                        target,
                        id,
                        crate::model::MessageRole::Assistant,
                        format!(
                            "{}\n\n{}",
                            employee.job_title,
                            employee.blocker.as_deref().unwrap_or_default()
                        ),
                        None,
                    )?;
                    return Ok(BossResult::Saved);
                }
                // A chain-bound blocker stays quiet — the attempt's sealed
                // disposition carries it as one incident's exception.
                if !chain_bound
                    && let Some(supervisor) = self.boss.report_target(&employee)
                {
                    let prompt = format!(
                        "Employee {} ({}) reports a blocker that needs your attention: {}",
                        employee.identity.name,
                        employee.session_id,
                        employee.blocker.as_deref().unwrap_or_default()
                    );
                    let trigger = crate::model::ReportTrigger::new(
                        &employee,
                        crate::model::ReportTriggerKind::Blocker,
                    );
                    self.deliver_employee_report(
                        supervisor,
                        prompt,
                        employee.session_id,
                        Some(trigger),
                        events,
                    )?;
                }
                Ok(BossResult::Saved)
            }
            BossOperation::Transcript { session_id, turn } => {
                self.boss.authorize_transcript(caller, session_id)?;
                let result = self.agent_read_session(caller, Some(session_id), None, None, turn)?;
                let ResponsePayload::AgentSessionTranscript { transcript } = result else {
                    unreachable!()
                };
                Ok(BossResult::Transcript { transcript })
            }
            BossOperation::HistorySearch {
                query,
                project,
                person,
                after,
                before,
                kind,
                limit,
                offset,
            } => {
                if caller.is_some_and(|id| !self.boss.is_counsel(id) && !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can search history");
                }
                // `None` scopes to the boss's reach — every retained record,
                // archives included — for the human and the boss alike.
                let result = self.history_search_scoped(
                    None,
                    &query,
                    project.as_deref(),
                    person.as_deref(),
                    after.as_deref(),
                    before.as_deref(),
                    kind,
                    limit,
                    offset,
                )?;
                Ok(BossResult::HistorySearch { result })
            }
            BossOperation::Speak { parts } => {
                let parts = self.boss.speak_parts(caller, parts)?;
                let delivered = events.speech_requested(Uuid::new_v4(), parts);
                Ok(BossResult::Speak { delivered })
            }
            BossOperation::Context => {
                if caller.is_some_and(|id| !self.boss.is_counsel(id) && !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can read the work digest");
                }
                Ok(BossResult::Context {
                    context: self.boss_work_context().digest,
                })
            }
            BossOperation::Projects { action } => {
                if caller.is_some_and(|id| !self.boss.is_counsel(id) && !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can discover the project catalog");
                }
                use waku_protocol::projects::ProjectOperation;
                let state = self.task_state.lock();
                match action {
                    ProjectOperation::List => Ok(BossResult::Projects {
                        projects: waku_protocol::projects::catalog(&state.projects),
                    }),
                    ProjectOperation::Resolve { selector } => {
                        let project =
                            waku_protocol::projects::resolve_project(&state.projects, &selector)?;
                        Ok(BossResult::Project { project })
                    }
                }
            }
            BossOperation::RetryRotation => {
                anyhow::ensure!(
                    caller.is_none(),
                    "only the human can retry a Boss session refresh"
                );
                // No operation lock here — the reconciler takes it
                // internally, and its own settle checks decide whether
                // anything can move.
                self.reconcile_boss_rotation(crate::model::unix_time())?;
                Ok(BossResult::State {
                    state: self.boss.document(),
                })
            }
            BossOperation::Clear => {
                anyhow::ensure!(caller.is_none(), "only the human can clear the Boss chat");
                let (result, retired) =
                    self.boss.with_operation_lock(|| self.clear_boss_chat())?;
                // Retired runtime teardown parks on the event-pump gate,
                // so it runs after the operation lock dropped — same
                // posture the reconciler takes for rotated chats.
                for id in retired {
                    if let Err(error) = self.remove_session(id) {
                        eprintln!("Boss chat clear could not remove session {id}: {error:#}");
                    }
                }
                Ok(result)
            }
            BossOperation::TaskHandoffs => {
                anyhow::ensure!(caller.is_none(), "only a human can inspect task handoffs");
                Ok(BossResult::TaskHandoffs {
                    rows: self.boss_task_handoffs(),
                })
            }
            BossOperation::Roster => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can read the employee roster");
                }
                let boss = self.boss.document();
                let state = self.task_state.lock();
                Ok(BossResult::Roster {
                    roster: crate::boss_context::employee_roster(
                        &boss,
                        &state.sessions,
                        &state.projects,
                    ),
                })
            }
            BossOperation::SetResourcePolicy {
                expected_revision,
                model_limits,
                host,
            } => self.boss.with_operation_lock(|| {
                let policy =
                    self.boss
                        .set_resource_policy(caller, expected_revision, model_limits, host)?;
                if let Some(host) = &policy.host {
                    self.resource_broker()?.set_policy(host)?;
                }
                self.wake_summon_queue();
                Ok(BossResult::ResourcePolicySet { policy })
            }),
            BossOperation::SetOutcomeState {
                outcome,
                state,
                evidence,
            } => self.boss.with_operation_lock(|| {
                let (record, stop) = self
                    .boss
                    .set_outcome_state(caller, outcome, state, evidence)?;
                // A closed outcome retires the assignments it reports —
                // a cancelled parent's whole roster, a completed one's
                // stranded queue. The cancel mark lands before teardown
                // so the settles classify as intentional, and late
                // results stay history that cannot revive the record.
                self.stop_outcome_assignments(
                    stop,
                    match state {
                        waku_protocol::boss::OutcomeState::Completed => "Outcome completed",
                        _ => "Outcome cancelled",
                    },
                )?;
                // A reopened outcome can un-gate a waiting finishing
                // assignment — re-run dispatch either way.
                self.wake_summon_queue();
                let _ = record;
                Ok(BossResult::State {
                    state: self.boss.document(),
                })
            }),
            BossOperation::ResolveHandoff {
                outcome,
                handoff,
                decision,
            } => {
                let result = self
                    .boss
                    .with_operation_lock(|| -> anyhow::Result<BossResult> {
                        let (record, stop) =
                            self.boss
                                .resolve_handoff(caller, outcome, handoff, decision)?;
                        // A `completeOutcome` decision retires the same stranded
                        // queue a direct completion reports.
                        self.stop_outcome_assignments(stop, "Outcome completed")?;
                        // A settled handoff can unblock a waiting finishing
                        // assignment — re-run the dispatch pass after the decision.
                        self.wake_summon_queue();
                        let _ = record;
                        Ok(BossResult::State {
                            state: self.boss.document(),
                        })
                    })?;
                // Cleared handoffs can unblock a completed finisher chain's
                // deferred outcome closure.
                self.drive_chains();
                Ok(result)
            }
            BossOperation::SetProjectSubmissions { project, enabled } => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can configure project submissions");
                }
                let mut state = self.task_state.lock();
                registered_project_mut(&mut state, &project)?.submissions_enabled = enabled;
                self.task_store.save(&mut state)?;
                drop(state);
                self.notify_task_state();
                Ok(BossResult::Saved)
            }
            BossOperation::SetProjectQaBranch { project, branch } => {
                if caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss or a human can configure a project's QA branch");
                }
                let branch = match branch {
                    Some(branch) if !branch.trim().is_empty() => {
                        Some(crate::review::qa_branch_checked(&branch)?)
                    }
                    _ => None,
                };
                let mut state = self.task_state.lock();
                registered_project_mut(&mut state, &project)?.qa_branch = branch;
                self.task_store.save(&mut state)?;
                drop(state);
                self.notify_task_state();
                Ok(BossResult::Saved)
            }
            BossOperation::Eval { script } => {
                let duo = caller == Some(self.duo_session_id());
                if !duo && caller.is_some_and(|id| !self.boss.has_boss_authority(id)) {
                    bail!("only the boss, Duo, or a human can eval boss scripts");
                }
                // The scope keys on the boss session, so a human client and
                // the boss itself share it; a replaced boss chat gets a
                // fresh one.
                let session = caller
                    .or_else(|| self.boss.document().session_id)
                    .unwrap_or_else(Uuid::nil);
                self.boss.eval(session, &script, &|operation| {
                    // Duo gets only its delegation adapter, never the Boss's
                    // scripting authority over employees, files, or settings.
                    if duo && !matches!(&operation, BossOperation::Duo {
                        action: waku_protocol::duo::DuoOperation::Delegate { .. }
                    }) {
                        bail!("Duo scripts may only delegate work through Boss");
                    }
                    self.submit_boss_operation(caller, operation, events)
                })
            }
            BossOperation::Memory { operation } => {
                // Ordinary task agents — callers outside the roster — reach
                // the project bucket of the task they serve. Roster members
                // keep the service's own employee/boss resolution, and a
                // task still stamped boss-managed after the roster dropped
                // it gets neither.
                let caller_project = caller
                    .filter(|id| !self.boss.is_managed(*id))
                    .filter(|id| {
                        !self
                            .task_state
                            .lock()
                            .sessions
                            .iter()
                            .any(|session| session.id == *id && session.boss_managed)
                    })
                    .and_then(|id| self.session_memory_project(id));
                let retract_target = match &operation {
                    MemoryOperation::Retract {
                        note_id, session, ..
                    } => Some((note_id.clone(), *session)),
                    _ => None,
                };
                let result = self.boss.memory(caller, caller_project, operation)?;
                // Every confirmed note leaves a durable card in the
                // recording session's transcript — the row the user's undo
                // hangs off. The note already persisted, so a failed
                // marker logs rather than reporting the record as failed.
                if let Some(session_id) = caller
                    && let BossResult::Memory {
                        recorded: Some(note),
                        bucket_name,
                        ..
                    } = &result
                    && let Err(error) = self.post_memory_marker(
                        session_id,
                        note,
                        bucket_name.as_deref(),
                        events,
                    )
                {
                    eprintln!("could not post memory transcript marker: {error:#}");
                }
                // A retract settles that card to its removed state — the
                // marker is durable transcript history, so the card reads
                // removed on reopen, not just in the live view.
                if let Some((note_id, session_hint)) = retract_target
                    && matches!(
                        &result,
                        BossResult::Memory {
                            retracted: Some(_),
                            ..
                        }
                    )
                {
                    self.settle_memory_marker(session_hint, &note_id, events);
                }
                Ok(result)
            }
            operation => {
                let rename = matches!(operation, BossOperation::Rename { .. });
                let employee_rename = match &operation {
                    BossOperation::RenameEmployee { session_id, .. } => Some(*session_id),
                    _ => None,
                };
                // Persona-text operations re-inject the changed
                // instructions into the sessions that carry them — the
                // boss chat for its own persona and each live employee
                // assigned the edited role — so the next turn (or resume,
                // or a queued ticket's dispatch) composes the current
                // saved text while a running turn keeps what it began
                // with.
                let personas_before: std::collections::HashMap<Uuid, String> = match operation {
                    BossOperation::UpsertPersona { .. }
                    | BossOperation::DeletePersona { .. }
                    | BossOperation::PersonaDefault { .. } => self
                        .boss
                        .document()
                        .personas
                        .iter()
                        .map(|persona| (persona.id, persona.markdown.clone()))
                        .collect(),
                    _ => Default::default(),
                };
                // Recording the Employee base choice can release tickets
                // held on the unresolved marker — re-run the dispatch pass.
                let base_choice = matches!(
                    operation,
                    BossOperation::PersonaDefault {
                        action: waku_protocol::boss::PersonaDefaultAction::ChooseEmployeeBase { .. },
                    }
                );
                let result = self.boss.handle(caller, operation)?;
                if base_choice {
                    self.wake_summon_queue();
                }
                let boss = self.boss.document();
                if rename && let Some(session) = boss.session_id {
                    self.boss.reset_context(session);
                }
                if !personas_before.is_empty() {
                    for persona in &boss.personas {
                        if personas_before.get(&persona.id) == Some(&persona.markdown) {
                            continue;
                        }
                        if persona.id == boss.persona_id {
                            // The boss chat and every planning session
                            // compose the Boss persona.
                            if let Some(session) = boss.session_id {
                                self.boss.reset_context(session);
                            }
                            for plan in &boss.planning {
                                self.boss.reset_context(plan.session_id);
                            }
                        }
                        // The canonical Employee base sits beneath every
                        // employee's custom role — editing it reaches the
                        // whole roster, not just employees holding it as
                        // their selected persona.
                        let base_edit = boss.employee_persona_id == Some(persona.id);
                        // Expired employees reset too — a later resume
                        // composes the current text rather than the
                        // injection cached from its last turn.
                        for employee in boss
                            .employees
                            .iter()
                            .filter(|employee| base_edit || employee.persona_id == persona.id)
                        {
                            self.boss.reset_context(employee.session_id);
                        }
                    }
                }
                if let Some(session_id) = employee_rename {
                    // The renamed employee's next prompt re-injects its
                    // persona block so the new name reaches it.
                    self.boss.reset_context(session_id);
                }
                // A rename retitles the managed session so the sidebar and
                // top bar agree with the identity.
                let retitle = if rename {
                    boss.session_id.map(|id| (id, boss.identity.name.clone()))
                } else {
                    employee_rename.and_then(|id| {
                        boss.employees
                            .iter()
                            .find(|employee| employee.session_id == id)
                            .map(|employee| (id, employee.identity.name.clone()))
                    })
                };
                if let Some((session_id, title)) = retitle {
                    let mut state = self.task_state.lock();
                    if let Some(session) = state
                        .sessions
                        .iter_mut()
                        .find(|session| session.id == session_id)
                    {
                        session.title = title;
                        state.mark_session_dirty(session_id);
                        self.task_store.save(&mut state)?;
                    }
                }
                Ok(result)
            }
        }
    }

    /// The durable memory card in the recording session's transcript — the
    /// note's text, bucket label, and identity frozen at record time so
    /// the row still renders if the bucket is renamed or summarized away —
    /// plus the live-stream send a registered runtime can take. Like the
    /// summon marker it stays outside the turn's work fold.
    pub(super) fn post_memory_marker(
        &self,
        session_id: Uuid,
        note: &serde_json::Value,
        bucket_name: Option<&str>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RecordedNote {
            id: String,
            bucket_id: String,
            sequence: u64,
            kind: waku_protocol::boss::MemoryNoteKind,
            text: String,
            created_at: u64,
        }
        let note: RecordedNote =
            serde_json::from_value(note.clone()).context("invalid recorded memory note")?;
        let source_id = format!("memory-record-{}", note.id);
        {
            let mut state = self.task_state.lock();
            if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id) {
                self.task_store.hydrate(session)?;
                if session
                    .transcript_blocks
                    .iter()
                    .flat_map(|block| &block.activities)
                    .any(|activity| activity.source_id.as_deref() == Some(source_id.as_str()))
                {
                    // A confirmation retry must preserve the original card,
                    // including its removed state after the user undoes it.
                    return Ok(());
                }
            }
        }
        let document = self.boss.document();
        let recorded_by = if document.session_id == Some(session_id) {
            Some(document.identity.name.clone())
        } else {
            document
                .employees
                .iter()
                .find(|employee| employee.session_id == session_id)
                .map(|employee| employee.identity.name.clone())
        };
        let card = waku_protocol::model::MemoryRecordCard {
            note_id: note.id,
            bucket_id: note.bucket_id.clone(),
            bucket: bucket_name.unwrap_or(&note.bucket_id).to_owned(),
            sequence: note.sequence,
            kind: note.kind,
            text: note.text,
            created_at: note.created_at,
            recorded_by,
            retracted: false,
        };
        let mut marker = crate::model::ActivityItem::new(
            Some(source_id),
            crate::model::ActivityKind::Tool,
            "Recorded a memory".to_owned(),
            None,
            true,
        )
        .with_tool_name(Some(waku_protocol::model::MEMORY_RECORD_TOOL_NAME));
        marker.arguments = Some(serde_json::to_string(&card)?);
        let event = DriverEvent::RichActivity(marker);
        record_boss_event(&self.task_state, &self.task_store, session_id, &event)?;
        // `Command::Boss` requests carry no runtime id — the agent CLI
        // sends nil — so the card must ride the session's registered
        // runtime or the hub's runtime check drops it. A session with no
        // live runtime gets the persisted marker only: there is no stream
        // to light up.
        if let Some(runtime_id) = self
            .sessions
            .lock()
            .get(&session_id)
            .map(|entry| entry.runtime_id)
        {
            let _ = events
                .for_session(session_id, runtime_id)
                .send(event_to_wire(event)?);
        }
        Ok(())
    }

    /// Patch a `memory_record` marker to its removed state after a
    /// successful `Retract`. `session_hint` names the transcript the undo
    /// came from; without it, hydrated sessions are scanned for the
    /// marker's source id — a marker sitting in an unhydrated transcript
    /// keeps its recorded payload until that session loads.
    fn settle_memory_marker(&self, session_hint: Option<Uuid>, note_id: &str, events: &EventSink) {
        let source_id = format!("memory-record-{note_id}");
        let mut state = self.task_state.lock();
        let hinted =
            session_hint.and_then(|id| state.sessions.iter_mut().find(|session| session.id == id));
        fn scan_marker(
            session: &mut AgentSession,
            source_id: &str,
        ) -> Option<crate::model::ActivityItem> {
            for block in &mut session.transcript_blocks {
                for activity in &mut block.activities {
                    if activity.source_id.as_deref() != Some(source_id) {
                        continue;
                    }
                    let mut card = activity
                        .arguments
                        .as_deref()
                        .and_then(waku_protocol::model::MemoryRecordCard::parse)?;
                    if card.retracted {
                        return None;
                    }
                    card.retracted = true;
                    activity.title = "Removed a memory".to_owned();
                    activity.arguments = serde_json::to_string(&card).ok();
                    return Some(activity.clone());
                }
            }
            None
        }
        let mut settled = None;
        if let Some(session) = hinted {
            if self.task_store.hydrate(session).is_ok()
                && let Some(item) = scan_marker(session, &source_id)
            {
                session.updated_at = crate::model::unix_time();
                settled = Some((session.id, item));
            }
        } else {
            // No transcript hint: only already-hydrated sessions are
            // scanned — loading every skeleton to find one marker costs
            // more than the settle is worth, and an unloaded marker's
            // card settles the next time the note is retracted from it.
            for session in &mut state.sessions {
                if !session.detail_loaded {
                    continue;
                }
                if let Some(item) = scan_marker(session, &source_id) {
                    session.updated_at = crate::model::unix_time();
                    settled = Some((session.id, item));
                    break;
                }
            }
        }
        let Some((session_id, item)) = settled else {
            return;
        };
        state.mark_session_dirty(session_id);
        if let Err(error) = self.task_store.save(&mut state) {
            eprintln!("could not persist memory marker settle: {error:#}");
        }
        drop(state);
        // The live transcript replaces the activity in place by source id —
        // the open card flips to removed without a session reload.
        let Some(runtime_id) = self
            .sessions
            .lock()
            .get(&session_id)
            .map(|entry| entry.runtime_id)
        else {
            return;
        };
        if let Ok(wire) = event_to_wire(DriverEvent::RichActivity(item)) {
            let _ = events.for_session(session_id, runtime_id).send(wire);
        }
    }

    /// Creates the boss's chat session and records it on the boss document.
    /// `BossOperation::Open` reaches this when the document names no session
    /// or the row it names is gone. The fresh session is returned whole —
    /// it is detail-complete the moment it exists.
    pub(super) fn create_boss_chat_session(
        &self,
        project: Project,
        title: String,
        provider: ProviderKind,
        model: Option<String>,
        mode: crate::model::RuntimeMode,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::BossResult;
        let mut session = AgentSession::new(project.id, provider);
        session.model = model;
        session.runtime_mode = mode;
        session.title = title;
        session.agent_rename_allowed = false;
        session.boss_managed = true;
        let id = session.id;
        {
            let mut state = self.task_state.lock();
            state.push_session(session.clone());
            if self.boss.uses_database() {
                let batch = self.task_store.save_batch(&mut state);
                let mut host = self.task_store.session_commit(&batch);
                if let Err(error) = self.boss.set_session_id_with(id, &mut host) {
                    state.sessions.retain(|session| session.id != id);
                    state.unmark_sessions_dirty(&std::collections::HashSet::from([id]));
                    return Err(error);
                }
                state.unmark_sessions_dirty(&batch.dirty_ids);
            } else {
                self.task_store.save(&mut state)?;
                self.boss.set_session_id(id)?;
            }
        }
        if self.boss.uses_database() {
            self.boss.notify_session_commit();
        }
        self.wake_summon_queue();
        Ok(BossResult::Session {
            session: Box::new(session),
            project: Box::new(project),
        })
    }

    /// The teardown an outcome transition's stop list drives: the durable
    /// cancel mark lands before the interrupt row and the finish so a
    /// racing settle classifies as the intentional stop it is, and late
    /// results stay history that cannot revive the record.
    pub(super) fn stop_outcome_assignments(
        &self,
        stop: Vec<Uuid>,
        notice: &'static str,
    ) -> anyhow::Result<()> {
        for session_id in stop {
            self.boss.mark_cancelled(session_id)?;
            record_daemon_interrupt(&self.task_state, &self.task_store, session_id, Some(notice))?;
            self.finish_boss_employee(
                session_id,
                false,
                waku_protocol::boss::EmployeeSettle::Stopped,
            )?;
        }
        Ok(())
    }

    /// `drain` yields while the session's provider turn is still open —
    /// the settle path passes it so a turn that began between the settle
    /// event and this pass runs to its own boundary, and that settle
    /// re-drives the finish. Stops, launch failures, and restart recovery
    /// pass `false`: they tear a live turn down on purpose. `settle`
    /// reports how the admission ended so the expired record can carry a
    /// legible cause rather than a bare dead row.
    pub(crate) fn finish_boss_employee(
        &self,
        session_id: Uuid,
        drain: bool,
        settle: waku_protocol::boss::EmployeeSettle,
    ) -> anyhow::Result<()> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        // `finishing` persists while the teardown runs — the model slot
        // stays claimed through shutdown, so a crash mid-finish leaves a
        // reconciling record instead of a leaked or double-counted slot.
        // The session's terminal verdict feeds the wave tally — read it
        // before the durable transition commits the member's outcome.
        let failed = self
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| session.status == SessionStatus::Failed);
        // Leftovers are unknown until the tail reads the session document
        // — the preliminary classification here is what a restart would
        // recover if the tail never ran.
        let cause = waku_protocol::boss::ExpiryCause::for_settle(settle, failed, 0, false);
        let Some(employee) = self
            .boss
            .begin_finishing(session_id, failed, drain, cause)?
        else {
            return Ok(());
        };
        self.finish_boss_employee_tail(session_id, &employee, settle)
    }

    /// The teardown after `begin_finishing` — also driven directly by
    /// restart recovery for records already parked at `finishing`. The
    /// steps tolerate a resumed run: teardown no-ops on a missing
    /// runtime, and expiry commits the report and released reservations
    /// together. Delivery retries from that snapshot with a stable message id.
    pub(super) fn finish_boss_employee_tail(
        &self,
        session_id: Uuid,
        employee: &waku_protocol::boss::BossEmployee,
        settle: waku_protocol::boss::EmployeeSettle,
    ) -> anyhow::Result<()> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        self.integrations.revoke_task(session_id);
        // An unanswered ask's question outlives its waiter — capture it
        // before session teardown drains it as cancelled.
        let pending_question = self.agent.pending_ask_question(session_id);
        let removed = self.remove_runtime(session_id, None, true);
        if let Some(entry) = &removed {
            let sink = self
                .event_source
                .lock()
                .for_session(session_id, entry.runtime_id);
            // Attached clients keep their driver handle until the
            // runtime-ended signal lands; `end_session_runtime` alone
            // strands it — the same contract idle eviction follows — and
            // a stale handle pins the sidebar's last-known status, so a
            // dead employee keeps showing working forever.
            sink.notify_runtime_ended();
            sink.end_session_runtime();
        }
        drop_detached(removed);
        self.record_employee_commit(employee);
        let (body, failed, parked_prompts, final_message) = {
            let mut state = self.task_state.lock();
            let mut body = String::new();
            let mut failed = false;
            let mut parked = 0_u32;
            let mut final_message = String::new();
            // A session gone from the document still expires — the record
            // keeps the settle's classification rather than stranding at
            // `finishing` on a missing transcript.
            if let Some(index) = state
                .sessions
                .iter()
                .position(|session| session.id == session_id)
            {
                self.task_store.hydrate(&mut state.sessions[index])?;
                let session = &mut state.sessions[index];
                if session.active_turn_id().is_some() {
                    session.interrupt_active_turn(crate::model::TurnInterruption::Daemon);
                }
                failed = session.status == SessionStatus::Failed;
                if !failed {
                    session.status = SessionStatus::Idle;
                }
                // Daemon-owned parked prompts survive the expiry: the
                // mirrored queue is the revive path's backlog, so a
                // follow-up sent while the employee wound down still
                // reaches its next turn. The count lands on the settle
                // record.
                parked = session
                    .queued_messages
                    .iter()
                    .filter(|queued| queued.is_agent_owned())
                    .count() as u32;
                session
                    .queued_messages
                    .retain(|queued| queued.is_agent_owned());
                // The report carries a pointer index; finishing does not
                // record any of its claims as durable memory.
                let (rendered, _) =
                    crate::model::render_transcript_index(&session.transcript_index());
                body = rendered.trim_end().to_owned();
                // The employee's exact final message — the last thing it
                // actually said, not a daemon notice row — seals verbatim
                // into a chain handoff when this expiry belongs to one.
                final_message = session
                    .messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message.role == crate::model::MessageRole::Assistant
                            && message.notice.is_none()
                            && !message.hidden
                            && !message.content.trim().is_empty()
                    })
                    .map(|message| message.visible_content().to_owned())
                    .unwrap_or_default();
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
            (body, failed, parked, final_message)
        };
        // `begin_finishing` recorded the preliminary cause — a `finishing`
        // record recovered after a restart keeps it — so the tail only
        // fills leftovers and upgrades a clean settle whose queue or ask
        // outlived the turn.
        let cause = employee
            .expiry
            .as_ref()
            .map(|expiry| expiry.cause)
            .unwrap_or_else(|| {
                waku_protocol::boss::ExpiryCause::for_settle(
                    settle,
                    failed,
                    parked_prompts,
                    pending_question.is_some(),
                )
            });
        let cause = match (cause, pending_question.is_some(), parked_prompts > 0) {
            (waku_protocol::boss::ExpiryCause::Finished, true, _) => {
                waku_protocol::boss::ExpiryCause::UnansweredAsk
            }
            (waku_protocol::boss::ExpiryCause::Finished, false, true) => {
                waku_protocol::boss::ExpiryCause::ParkedWork
            }
            (cause, ..) => cause,
        };
        // The settle that ended the admission reads honestly in the
        // transcript — a restart or provider exit is nobody's "you
        // stopped". A recovered `finishing` rerun skips a row the first
        // pass already wrote.
        if let Some(text) = cause.notice() {
            let mut state = self.task_state.lock();
            if let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                && self.task_store.hydrate(session).is_ok()
                && !session.messages.iter().any(|message| {
                    matches!(
                        &message.notice,
                        Some(crate::model::TranscriptNotice::Status {
                            kind: crate::model::TranscriptNoticeStatus::Interrupted,
                        })
                    )
                })
            {
                session.push_notice_message(
                    crate::model::MessageRole::Assistant,
                    text,
                    crate::model::TranscriptNotice::Status {
                        kind: crate::model::TranscriptNoticeStatus::Interrupted,
                    },
                );
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
        }
        let expiry = waku_protocol::boss::EmployeeExpiry {
            completion_report_id: None,
            cause,
            resumable: cause.resumable(),
            parked_prompts,
            pending_question,
        };
        // Capacity releases exactly once, after the runtime is gone —
        // `complete_expiry` hands back the ticket's reservations only on
        // the winning expiry, and the broker's release keeps resident
        // devices under their own retention rules. Waking the scheduler
        // is what pulls the next queued ticket forward.
        let completion = self.boss.complete_expiry_with_report(
            session_id,
            expiry,
            body,
            failed,
            final_message,
            settle,
        )?;
        for reservation in &completion.reservations {
            if let Ok(broker) = self.resource_broker() {
                broker.release_admission(session_id, *reservation);
            }
        }
        self.wake_summon_queue();
        if let Some(id) = completion.report_id
            && let Some(report) = self
                .boss
                .pending_completion_reports()
                .into_iter()
                .find(|report| report.id == id)
        {
            self.deliver_completion_report(report)?;
        }
        Ok(())
    }

    fn actor_blocker_decision(
        &self,
        caller: Option<Uuid>,
        employee: Uuid,
        instruction: &str,
    ) -> anyhow::Result<Option<(Uuid, crate::model::Message)>> {
        use crate::model::{Message, MessageRole, ReportTriggerKind, TranscriptNotice};
        let Some(boss) = caller.filter(|id| self.boss.is_boss_principal(*id)) else {
            return Ok(None);
        };
        let Some(actor) = self
            .boss
            .employee_including_retired(employee)
            .filter(|entry| entry.work_goal == waku_protocol::boss::EmployeeGoal::Actor)
        else {
            return Ok(None);
        };
        let Some(blocker) = actor.blocker else {
            return Ok(None);
        };
        let mut state = self.task_state.lock();
        let Some(session) = state.session_mut(boss) else {
            return Ok(None);
        };
        self.task_store.hydrate(session)?;
        let Some(turn) = session.active_turn_id() else {
            return Ok(None);
        };
        let trigger = session
            .messages
            .iter()
            .rev()
            .take_while(|message| message.turn_id.is_none() || message.turn_id == Some(turn))
            .filter_map(|message| message.report_trigger.as_ref())
            .find(|trigger| {
                trigger.employee == employee
                    && matches!(
                        trigger.kind,
                        ReportTriggerKind::Blocker | ReportTriggerKind::FinishedWithBlocker
                    )
            });
        Ok(trigger.map(|trigger| {
            let mut message = Message::new_for_turn(MessageRole::System, instruction, turn);
            message.id = Uuid::from_u128(trigger.event_id.as_u128() ^ 2);
            message.notice = Some(TranscriptNotice::BossDecision { employee, blocker });
            (boss, message)
        }))
    }

    fn post_actor_blocker_decision(
        &self,
        decision: Option<(Uuid, crate::model::Message)>,
    ) -> anyhow::Result<()> {
        let Some((boss, message)) = decision else {
            return Ok(());
        };
        if let Some(crate::model::TranscriptNotice::BossDecision { employee, .. }) = &message.notice
            && self.boss.record_chat_decision(*employee, message.id, &message.content)?
            && let Some(chat) = self.boss.identity_and_session().1
            && chat != self.boss_active_alias(boss)
        {
            // A coordinator's decision belongs in the visible chat, but must
            // never count as an action by an unrelated turn running there.
            let mut visible = message.clone();
            visible.turn_id = None;
            self.publish_boss_chat_message(chat, visible)?;
        }
        self.publish_boss_chat_message(boss, message)
    }

    pub(super) fn post_boss_transcript_message(
        &self,
        target: Uuid,
        id: Uuid,
        role: crate::model::MessageRole,
        content: String,
        notice: crate::model::TranscriptNotice,
    ) -> anyhow::Result<()> {
        self.post_boss_chat_message(target, id, role, content, Some(notice))
    }

    pub(super) fn post_boss_chat_message(
        &self,
        target: Uuid,
        id: Uuid,
        role: crate::model::MessageRole,
        content: String,
        notice: Option<crate::model::TranscriptNotice>,
    ) -> anyhow::Result<()> {
        let mut message = crate::model::Message::new(role, content);
        message.id = id;
        message.notice = notice;
        self.publish_boss_chat_message(target, message)
    }

    pub(super) fn publish_boss_chat_message(
        &self,
        target: Uuid,
        message: crate::model::Message,
    ) -> anyhow::Result<()> {
        let target = self.boss_active_alias(target);
        let id = message.id;
        if self.try_boss_lineage_message_landed(target, id)? {
            return Ok(());
        }
        {
            let mut state = self.task_state.lock();
            let session = state
                .session_mut(target)
                .context("Boss transcript is unavailable")?;
            self.task_store.hydrate(session)?;
            if session.messages.iter().any(|known| known.id == id) {
                return Ok(());
            }
            session.messages.push(message.clone());
            state.mark_session_dirty(target);
            if let Err(error) = self.task_store.save(&mut state) {
                if let Some(session) = state.session_mut(target) {
                    session.messages.retain(|known| known.id != id);
                }
                return Err(error.into());
            }
        }
        let events = self.event_source.lock().clone();
        if let Some(runtime_id) = self
            .sessions
            .lock()
            .get(&target)
            .map(|entry| entry.runtime_id)
        {
            let _ = events.for_session(target, runtime_id).send(event_to_wire(
                DriverEvent::TranscriptMessage(Box::new(message)),
            )?);
        }
        self.notify_task_state();
        Ok(())
    }

    pub(super) fn deliver_completion_report(
        &self,
        report: waku_protocol::boss::EmployeeCompletionReport,
    ) -> anyhow::Result<()> {
        let lifecycle = self.runtime_lifecycles.session(report.employee.session_id);
        let _owner = lifecycle.lock();
        if !self
            .boss
            .pending_completion_reports()
            .iter()
            .any(|pending| pending.id == report.id)
        {
            return Ok(());
        }
        let waku_protocol::boss::EmployeeCompletionReport {
            id,
            settle,
            employee,
            assignment: assignment_finish,
            body,
            failed,
            final_message,
            reservations,
        } = report;
        let session_id = employee.session_id;
        for reservation in reservations {
            self.resource_broker()?
                .release_admission(session_id, reservation);
        }
        // A chain-bound expiry takes the sealed-handoff path — the chain
        // owns the silence, the successor's admission, and any exception
        // the seal owes. An adapter error still suppresses the ordinary
        // report: duplicated evidence is better than a wrong wake.
        let actor_events_target = self
            .boss
            .identity_and_session()
            .1
            .unwrap_or(employee.supervisor_id);
        let chained = self.finish_chain_attempt(&employee, settle, failed, &final_message)?;
        if employee.work_goal == waku_protocol::boss::EmployeeGoal::Actor {
            use crate::model::{MessageRole, TranscriptNotice};
            if let Some(row) = self
                .boss_task_handoff_rows(Some(session_id))
                .into_iter()
                .find(|row| !row.workspace_unavailable)
            {
                self.post_boss_transcript_message(
                    actor_events_target,
                    Uuid::from_u128(id.as_u128() ^ 1),
                    MessageRole::System,
                    row.job_title,
                    TranscriptNotice::BossNeedsHandoff {
                        employee: session_id,
                        project: row.project_name,
                        outcome: row.outcome,
                    },
                )?;
            }
        }
        if chained {
            self.boss.completion_report_delivered(id)?;
            self.deliver_wave_notifications();
            return Ok(());
        }
        use crate::model::{MessageRole, TranscriptNotice};
        use waku_protocol::boss::EmployeeGoal;

        let expiry = employee.expiry.as_ref();
        let interrupted = expiry.is_some_and(|expiry| expiry.reports());
        let blocked = employee.blocker.is_some() || failed || interrupted;
        let launch_failed = matches!(settle, waku_protocol::boss::EmployeeSettle::LaunchFailed);
        let failed_without_blocker = (failed
            || expiry.is_some_and(|expiry| expiry.cause == waku_protocol::boss::ExpiryCause::Failed))
            && employee.blocker.is_none()
            && expiry.is_none_or(|expiry| expiry.pending_question.is_none());
        if !employee.cancelled
            && (launch_failed || failed_without_blocker)
            && matches!(assignment_finish, crate::boss::AssignmentFinish::Quiet)
        {
            let text = if launch_failed {
                employee.blocker.as_ref().map_or_else(
                    || format!("{} could not start.", employee.job_title),
                    |reason| format!("{} could not start. {reason}", employee.job_title),
                )
            } else {
                format!("{} ended before it could finish.", employee.job_title)
            };
            if let Some(post_message) = self.boss.record_chat_employee_failure(
                session_id,
                id,
                employee.expired_at,
                text.clone(),
            )? {
                if post_message {
                    self.post_boss_chat_message(actor_events_target, id, MessageRole::Assistant, text, None)?;
                }
                return self.boss.completion_report_delivered(id);
            }
        }
        if !employee.cancelled && employee.work_goal == EmployeeGoal::Assistant && !blocked {
            if let Some(prompt) = employee
                .ticket
                .as_ref()
                .and_then(|ticket| ticket.assistant_prompt)
                && !final_message.trim().is_empty()
            {
                let excerpt = {
                    let mut state = self.task_state.lock();
                    let mut excerpt = String::new();
                    if let Some(session) = state.session_mut(employee.supervisor_id) {
                        self.task_store.hydrate(session)?;
                        if let Some(message) =
                            session.messages.iter().find(|message| message.id == prompt)
                        {
                            excerpt = message
                                .visible_content()
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(120)
                                .collect();
                        }
                    }
                    excerpt
                };
                self.boss.record_chat_answer(
                    id,
                    prompt,
                    session_id,
                    employee.expired_at,
                    final_message.clone(),
                )?;
                self.post_boss_transcript_message(
                    if self.boss.chat_coordinator_status(employee.supervisor_id).is_some() {
                        actor_events_target
                    } else {
                        employee.supervisor_id
                    },
                    id,
                    MessageRole::Assistant,
                    final_message,
                    TranscriptNotice::BossAnswer { prompt, excerpt },
                )?;
            }
            return self.boss.completion_report_delivered(id);
        }
        if employee.work_goal == EmployeeGoal::Actor {
            if matches!(assignment_finish, crate::boss::AssignmentFinish::Completed)
                && let Some(assignment) = &employee.assignment
                && let Some(outcome) = self
                    .boss
                    .document()
                    .outcomes
                    .into_iter()
                    .find(|outcome| outcome.id == assignment.outcome_id)
            {
                if self.boss.record_chat_outcome(
                    session_id,
                    id,
                    employee.expired_at,
                    outcome.outcome.clone(),
                )? {
                    self.post_boss_transcript_message(
                        actor_events_target,
                        id,
                        MessageRole::System,
                        outcome.outcome,
                        TranscriptNotice::BossOutcomeCompleted {
                            outcome: outcome.id,
                        },
                    )?;
                }
            }
            if !blocked
                && !matches!(
                    assignment_finish,
                    crate::boss::AssignmentFinish::Conflict { .. }
                )
            {
                return self.boss.completion_report_delivered(id);
            }
        }
        // The work kind the summon fixed decides whether a clean finish
        // reports: an errand's lands with the supervisor (escalating to
        // the boss when the supervisor cannot take prompts), while a
        // unlinked goal's stays silent — the record lists on the client's
        // Goals page instead. Approved plan work always wakes its supervisor
        // with the durable queue so it can review and advance the chain.
        // An interruption reports for either kind, and so does a settle
        // that left prompts parked or an ask unanswered.
        // A cancelled record expired on a supervisor's stop — intentional,
        // already visible on the record, and not a failure. It never wakes
        // the supervisor: whoever stopped it already knows.
        let continuation = self.boss.plan_continuation_context(&employee);
        let blocker_needs_report = if let Some(blocker) = employee.blocker.as_deref() {
            match self.boss.direct_chat_blocker(session_id, blocker) {
                Some(id) => !self.try_boss_lineage_message_landed(actor_events_target, id)?,
                None => true,
            }
        } else {
            false
        };
        // A linked assignment's success semantics sit above the work-kind
        // switch: an ordinary success always hands off with its intent, a
        // completion conflict always reports, and an accepted finish is
        // silent even when the kind or settings would report.
        let reports = !employee.cancelled
            && !matches!(assignment_finish, crate::boss::AssignmentFinish::Completed)
            && (matches!(
                assignment_finish,
                crate::boss::AssignmentFinish::Handoff { .. }
                    | crate::boss::AssignmentFinish::Conflict { .. }
            ) || employee.work_goal == waku_protocol::boss::EmployeeGoal::Errand
                || continuation.is_some()
                || blocker_needs_report
                || failed
                || interrupted);
        if reports {
            let Some(supervisor) = self.boss.report_target(&employee) else {
                return Ok(());
            };
            use waku_protocol::boss::ExpiryCause;
            let cause = expiry.map(|expiry| expiry.cause);
            // A repeat interruption names its ordinal — a crash loop
            // reads "interruption #3" rather than another first failure.
            let ordinal = employee
                .ticket
                .as_ref()
                .map(|ticket| ticket.interruptions.len())
                .filter(|count| *count > 1)
                .map(|count| format!(" This is interruption #{count} on its ticket."))
                .unwrap_or_default();
            let detail = match cause {
                Some(ExpiryCause::Restarted) => {
                    "was interrupted by a daemon restart and expired".to_owned()
                }
                Some(ExpiryCause::ExitedMidTurn) => {
                    "was interrupted — the provider process exited mid-turn — and expired"
                        .to_owned()
                }
                Some(ExpiryCause::ExitedIdle) => {
                    "expired — the provider process exited while it was idle".to_owned()
                }
                Some(ExpiryCause::Failed) => "expired with a failed turn".to_owned(),
                Some(ExpiryCause::ParkedWork) => format!(
                    "expired with {} parked prompt{} that never delivered",
                    expiry.map(|expiry| expiry.parked_prompts).unwrap_or(0),
                    if expiry.is_some_and(|expiry| expiry.parked_prompts == 1) {
                        ""
                    } else {
                        "s"
                    }
                ),
                Some(ExpiryCause::UnansweredAsk) => {
                    "expired with an unanswered question for the user".to_owned()
                }
                Some(ExpiryCause::Stopped) => "was stopped and expired".to_owned(),
                _ => "has finished and expired".to_owned(),
            };
            let blocker = match employee.blocker.as_deref() {
                Some(note) if self.employee_blocker_reported(supervisor, session_id, note)? => {
                    " It flagged a blocker.".to_owned()
                }
                Some(note) => format!(" It flagged a blocker: {note}"),
                None => String::new(),
            };
            let mut prompt = format!(
                "Employee {} ({session_id}) {detail}.{ordinal}{blocker}",
                employee.identity.name
            );
            if let Some(expiry) = expiry {
                if let Some(question) = &expiry.pending_question {
                    prompt.push_str(&format!(" Its unanswered question: \"{question}\""));
                }
                if expiry.parked_prompts > 0 && expiry.cause != ExpiryCause::ParkedWork {
                    prompt.push_str(&format!(
                        " {} parked prompt{} survived the expiry and drain behind the continuation note if it resumes.",
                        expiry.parked_prompts,
                        if expiry.parked_prompts == 1 { "" } else { "s" }
                    ));
                }
                if interrupted && expiry.resumable {
                    prompt.push_str(&format!(
                        " It is resumable — goddard-agent boss resume {session_id} revives it in place with its transcript and workspace intact."
                    ));
                }
            }
            prompt.push_str(&format!(
                " Its transcript index follows. Read relevant turns using goddard-agent boss transcript {session_id} --turn N.\n\n{body}"
            ));
            match &assignment_finish {
                crate::boss::AssignmentFinish::Handoff { id, intent } => {
                    let outcome_id = employee
                        .assignment
                        .as_ref()
                        .map(|assignment| assignment.outcome_id)
                        .unwrap_or_default();
                    prompt.push_str(&format!(
                        "\n\nOutcome handoff {id} is pending — the assignment served outcome {outcome_id}. Planned after success: \"{intent}\" Resolve it explicitly with goddard-agent boss script --text 'op(#{{type:\"resolveHandoff\", outcome:\"{outcome_id}\", handoff:\"{id}\", decision:#{{type:\"assign\", assignment:\"<employee sessionId>\"}} | #{{type:\"dismiss\"}} | #{{type:\"completeOutcome\", evidence:\"...\"}})' — reading this report does not settle it."
                    ));
                }
                crate::boss::AssignmentFinish::Conflict { reason } => {
                    let outcome_id = employee
                        .assignment
                        .as_ref()
                        .map(|assignment| assignment.outcome_id)
                        .unwrap_or_default();
                    prompt.push_str(&format!(
                        "\n\nIt was the finishing assignment for outcome {outcome_id}, but completion was refused: {reason}. The outcome is unfinished — resolve the outstanding items, then complete it explicitly or assign a new finishing assignment."
                    ));
                }
                _ if employee
                    .assignment
                    .as_ref()
                    .is_some_and(|assignment| !assignment.finishes_outcome) =>
                {
                    let intent = employee
                        .assignment
                        .as_ref()
                        .map(|assignment| assignment.after_success.as_str())
                        .unwrap_or_default();
                    prompt.push_str(&format!("\n\nPlanned after success: \"{intent}\""));
                }
                _ => {}
            }
            if let Some(continuation) = continuation {
                prompt.push_str(&continuation);
            }
            // The marker carries the settle's verdict: interruption-class
            // causes mark `interrupted`; failure still outranks a flagged
            // blocker when the settle itself was clean.
            let kind = match cause {
                Some(
                    ExpiryCause::Restarted
                    | ExpiryCause::ExitedMidTurn
                    | ExpiryCause::ExitedIdle
                    | ExpiryCause::ParkedWork
                    | ExpiryCause::UnansweredAsk,
                ) => crate::model::ReportTriggerKind::Interrupted,
                _ if failed || cause == Some(ExpiryCause::Failed) => {
                    crate::model::ReportTriggerKind::Failed
                }
                _ if employee.blocker.is_some() => {
                    crate::model::ReportTriggerKind::FinishedWithBlocker
                }
                _ => crate::model::ReportTriggerKind::Finished,
            };
            let trigger = crate::model::ReportTrigger::new(&employee, kind);
            let events = self.event_source.lock().clone();
            if self.try_boss_lineage_message_landed(supervisor, id)? {
                self.boss.completion_report_delivered(id)?;
                return Ok(());
            }
            if interrupted {
                // Interruption reports take the blocker path — they reach
                // a busy supervisor mid-turn rather than queueing behind
                // its work.
                self.deliver_employee_report_with_id(
                    supervisor,
                    prompt,
                    session_id,
                    Some(trigger),
                    Some(id),
                    &events,
                )?;
            } else {
                self.queue_agent_prompt_with_id(
                    supervisor,
                    prompt,
                    Some(session_id),
                    true,
                    Some(id),
                    Some(trigger),
                    &events,
                )?;
            }
        }
        self.boss.completion_report_delivered(id)?;
        // This finish may have resolved a wave — drain its notice.
        self.deliver_wave_notifications();
        Ok(())
    }

    /// The report may be in the transcript, parked durably, or awaiting a
    /// steer's echo. Reuse those delivery records so expiry does not quote
    /// the same blocker again, including after a daemon restart.
    fn employee_blocker_reported(
        &self,
        supervisor: Uuid,
        employee: Uuid,
        blocker: &str,
    ) -> anyhow::Result<bool> {
        use crate::model::{ReportTrigger, ReportTriggerKind};
        let normalize = |text: &str| {
            text.trim()
                .trim_end_matches(['.', '!', '?'])
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
                .join(" ")
        };
        let blocker = normalize(blocker);
        let matches = |content: &str, trigger: Option<&ReportTrigger>| {
            trigger.is_some_and(|trigger| {
                trigger.employee == employee && trigger.kind == ReportTriggerKind::Blocker
            }) && content
                .split_once("reports a blocker that needs your attention: ")
                .is_some_and(|(_, report)| normalize(report) == blocker)
        };
        // A blocker the retired chat still holds — pending steer, parked
        // chip, or delivered row — must not re-report to the successor.
        for target in self.boss_lineage_sessions(supervisor) {
            if self.agent.has_pending_steer_matching(target, |steer| {
                matches(&steer.prompt, steer.report_trigger.as_ref())
            }) {
                return Ok(true);
            }
        }
        let mut state = self.task_state.lock();
        for target in self.boss_lineage_sessions(supervisor) {
            let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == target)
            else {
                continue;
            };
            self.task_store.hydrate(session)?;
            if session
                .messages
                .iter()
                .any(|message| matches(&message.content, message.report_trigger.as_ref()))
                || session
                    .queued_messages
                    .iter()
                    .any(|queued| matches(&queued.content, queued.report_trigger.as_ref()))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `control`'s `setWorkspace` action: one operation that stops the
    /// employee's running turn, rebinds the session — `local` returns it
    /// to the project's primary checkout, `worktree` forks a fresh
    /// daemon-managed worktree off `base_branch` — and resumes the same
    /// transcript there. Every fallible step runs before the turn is
    /// touched, so a failure leaves the employee running in its old
    /// workspace rather than stopped between the two.
    pub(super) fn control_employee_workspace(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        workspace: AgentWorkspace,
        base_branch: Option<String>,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::BossResult;
        self.boss.require_active(session_id)?;
        anyhow::ensure!(
            workspace != AgentWorkspace::Local || !self.employee_requires_verification(session_id),
            "Employees require a managed Git worktree"
        );
        if self.boss.employee(session_id).is_none() {
            bail!("a retired employee's workspace changes when it is revived");
        }
        if self.chain_binding(session_id).is_some() {
            bail!("chain employee workspaces move through chain controls");
        }
        let (project_path, old_path) = {
            let state = self.task_state.lock();
            let session = state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            if matches!(workspace, AgentWorkspace::Local) && session.workspace.is_local() {
                bail!("employee already runs in the project's primary checkout");
            }
            let project_path = state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)
                .map(|project| project.path.clone())
                .ok_or_else(|| anyhow!("employee session has no project to switch within"))?;
            let old_path = session
                .workspace
                .path()
                .unwrap_or(&project_path)
                .to_path_buf();
            (project_path, old_path)
        };
        if matches!(workspace, AgentWorkspace::Adopt) {
            bail!(
                "adopting a worktree is summon-only — setWorkspace accepts \"local\" or \"worktree\""
            );
        }
        let base_branch = base_branch
            .map(|branch| branch.trim().to_owned())
            .filter(|branch| !branch.is_empty());
        if matches!(workspace, AgentWorkspace::Worktree) && base_branch.is_none() {
            bail!("worktree workspaces require a base branch");
        }
        // Creation runs before the turn is touched so a Git failure leaves
        // the employee running in its old workspace.
        let created = match workspace {
            AgentWorkspace::Local => None,
            AgentWorkspace::Worktree => Some(crate::worktree::create(
                &project_path,
                None,
                base_branch.as_deref(),
                false,
                &[],
            )?),
            AgentWorkspace::Adopt => unreachable!("adopt is rejected above"),
        };
        // Persist the settle guard before cancellation can emit its close
        // event. The employee keeps its admission and live sidebar row;
        // startup recovery interrupts an abandoned move instead of leaving
        // a falsely expired record behind.
        if let Err(error) = self.boss.set_workspace_transition(session_id, true) {
            if let Some(worktree) = &created {
                let _ = crate::worktree::remove(&worktree.path, true);
            }
            return Err(error);
        }
        let switch = (|| -> anyhow::Result<()> {
            let lifecycle = self.runtime_lifecycles.session(session_id);
            let _owner = lifecycle.lock();
            if self.agent.has_open_turn(session_id)
                && let Some(entry) = self.sessions.lock().get(&session_id)
            {
                entry.driver.cancel();
            }
            let removed = self.remove_runtime(session_id, None, false);
            drop_detached(removed);
            // Retired providers cannot close the turn on the new owner's behalf.
            record_daemon_interrupt(&self.task_state, &self.task_store, session_id, None)?;
            let mut state = self.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            self.task_store.hydrate(session)?;
            let to = created
                .as_ref()
                .map(|worktree| worktree.path.clone())
                .unwrap_or_else(|| project_path.clone());
            session.workspace = match &created {
                Some(worktree) => SessionWorkspace::Worktree {
                    path: worktree.path.clone(),
                    name: worktree.name.clone(),
                    branch: None,
                    base_branch: base_branch.clone(),
                    adopted_by: None,
                    borrowed: false,
                },
                None => SessionWorkspace::Local,
            };
            // The next delivered prompt folds this in, the same one-shot
            // channel a provider switch uses — the transcript keeps the
            // employee's own messages verbatim.
            session.pending_provider_context = Some(format!(
                "Your supervisor moved this session to a different workspace — \
                 your working directory is now {}. Treat it as the project \
                 root: read and write files only under it. The checkout it ran \
                 in before, {}, still exists — absolute paths recorded earlier \
                 in this conversation point there, and anything you left \
                 uncommitted stayed behind.",
                to.display(),
                old_path.display()
            ));
            session.updated_at = crate::model::unix_time();
            state.mark_session_dirty(session_id);
            self.task_store.save(&mut state)?;
            Ok(())
        })();
        if let Err(error) = switch {
            let restored = self.boss.set_workspace_transition(session_id, false);
            // The fork only ever held a fresh checkout — nothing the
            // employee wrote — so abandoning it on a failed switch loses
            // nothing.
            if let Some(worktree) = &created {
                let _ = crate::worktree::remove(&worktree.path, true);
            }
            restored?;
            return Err(error);
        }
        self.boss.update_employee_ticket(session_id, |ticket| {
            ticket.workspace = Some(workspace);
            ticket.base_branch = base_branch;
            ticket.adopt_worktree = None;
        })?;
        self.boss.set_workspace_transition(session_id, false)?;
        self.queue_agent_prompt_hidden(
            session_id,
            "Continue the job you were assigned.".to_owned(),
            caller,
            events,
        )
        .context("the workspace switched, but the employee could not be resumed")?;
        Ok(BossResult::Saved)
    }
}
