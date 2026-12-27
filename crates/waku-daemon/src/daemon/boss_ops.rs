use super::*;

mod chains;
mod chat_session;
mod employee_control;
mod reporting;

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
            let document = self.boss.is_boss(session_id).then(|| self.boss.document());
            let mut state = self.task_state.lock();
            state.session_mut(session_id).and_then(|session| {
                self.task_store.hydrate(session).ok()?;
                let streamed = document.iter().flat_map(|state| {
                    state.chat_appearances.iter().rev()
                        .filter(|row| !row.repeated_context)
                        .filter_map(|row| state.chat_timeline.messages.get(&row.event_id))
                });
                let legacy = session.messages.iter().rev().filter(|message| {
                    !document.as_ref().is_some_and(|state| state.chat_timeline.messages.contains_key(&message.id))
                });
                let mut answers = streamed.chain(legacy)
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
                if let waku_protocol::boss::BossResult::State { state } | waku_protocol::boss::BossResult::ChatPage { state, .. } = &mut result {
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
                    if caller.is_some_and(|id| !self.boss.is_boss(id)) {
                        state.instruction_pins.clear();
                    }
                    if caller.is_some() {
                        state.chat_timeline = Default::default();
                        state.chat_prompts.clear();
                        state.chat_requests.clear();
                        state.chat_events.clear();
                        state.chat_appearances.clear();
                    }
                    if caller.is_some_and(|id| !self.boss.is_counsel(id)) {
                        state.counsel = Default::default();
                    }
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
            AutomationOperation, BossOperation, BossResult, MemoryOperation,
        };
        anyhow::ensure!(
            self.settings.get().boss_experiment_enabled,
            "Boss is disabled by the experiment setting"
        );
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
            BossOperation::GetChatPage { .. } | BossOperation::GetChatChanges { .. } => {
                self.boss.handle(caller, operation)
            }
            BossOperation::ChatViewport { viewport } => {
                self.boss.set_chat_viewport(caller, viewport, events.source_subscription())
            }
            BossOperation::SubmitChatPrompt { prompt, presentation, attachments } => {
                anyhow::ensure!(caller.is_none(), "only a human client can submit Boss Chat prompts");
                Ok(BossResult::ChatRouting {
                    routing: self.submit_chat_prompt(prompt, presentation, attachments, events)?,
                })
            }
            BossOperation::StopChatRequest { request_id, expected_version } => {
                anyhow::ensure!(caller.is_none(), "only a human client can stop a Boss Chat request");
                self.stop_chat_request(request_id, expected_version)?;
                Ok(BossResult::State { state: self.boss.document() })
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
                use waku_protocol::chains::ChainOperation;
                anyhow::ensure!(
                    matches!(action, ChainOperation::RecordResult { .. })
                        || caller.is_none_or(|id| self.boss.has_boss_authority(id)),
                    "only the boss or a human can inspect or control chains"
                );
                self.handle_boss_chain(caller, action)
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
                self.open_boss_chat(provider, model, mode)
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
                self.control_boss_employee(caller, session_id, action, events)
            }
            BossOperation::Resume { session_id } => {
                self.boss.with_employee_direction(caller, session_id, || {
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
                let previous = self.boss.direct_chat_blocker(caller, message.trim());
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
                    // Reposting the same visible blocker must not wake a second turn.
                    if previous == Some(id) {
                        return Ok(BossResult::Saved);
                    }
                }
                // A chain-bound blocker stays quiet — the attempt's sealed
                // disposition carries it as one incident's exception.
                if !chain_bound
                    && let Some(supervisor) = self.boss.report_target(&employee)
                {
                    let prompt = format!(
                        "Employee {} ({}) reports a blocker that needs your attention: {}",
                        employee.handle(),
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
            BossOperation::InspectEmployee { selector, runtime } => {
                let employee = self.boss.inspect_employee(caller, &selector)?;
                let runtime = if runtime {
                    self.boss.authorize_transcript(caller, employee.session_id)?;
                    self.employee_snapshot(employee.session_id)?.map(Box::new)
                } else {
                    None
                };
                Ok(BossResult::EmployeeInspection { employee: Box::new(employee), runtime })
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
                self.clear_boss_chat_and_retire_sessions()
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

}
