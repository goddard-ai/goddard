//! Employee controls and authorization under the operation lock.

use super::*;
use waku_protocol::boss::{BossResult, EmployeeControl};

impl WakuBackend {
    pub(super) fn control_boss_employee(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        action: EmployeeControl,
        events: &EventSink,
    ) -> anyhow::Result<BossResult> {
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
        if let EmployeeControl::ApproveLocalWrites { project } = &action {
            anyhow::ensure!(caller.is_none(), "Only a human can approve local edits");
            let lifecycle = self.runtime_lifecycles.session(session_id);
            let _owner = lifecycle.lock();
            let employee = self.boss.employee(session_id).context("Unknown employee")?;
            anyhow::ensure!(
                employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Queued
                    && employee.work_goal == waku_protocol::boss::EmployeeGoal::Actor
                    && employee.ticket.as_ref().is_some_and(|ticket| {
                        ticket.local_write_approved == Some(false)
                            && ticket.workspace == Some(AgentWorkspace::Local)
                            && ticket.project == *project
                    })
                    && employee_admission::outside_git(Path::new(project)),
                "This employee is no longer waiting for local edits in that folder"
            );
            self.boss.update_employee_ticket(session_id, |ticket| {
                ticket.local_write_approved = Some(true);
                ticket.blocked_by.clear();
            })?;
            drop(_owner);
            self.wake_summon_queue();
            return Ok(BossResult::Saved);
        }
        // `startNow` owns its locking: the flag commits under the
        // operation lock while the dispatch attempt runs after it
        // — a provider launch must never stall other operations.
        if matches!(&action, EmployeeControl::StartNow) {
            return self.control_employee_start_now(caller, session_id);
        }
        let direction = matches!(
            &action,
            EmployeeControl::Prompt { .. }
                | EmployeeControl::Steer { .. }
                | EmployeeControl::Stop
                | EmployeeControl::SetModel { .. }
                | EmployeeControl::SetWorkspace { .. }
                | EmployeeControl::SetAccess { .. }
        );
        self.boss.with_employee_direction(caller.filter(|_| direction), session_id, || {
            self.boss.require_control(caller, session_id)?;
            if matches!(&action, EmployeeControl::Prompt { .. } | EmployeeControl::Steer { .. })
                && let Some(reason) = self.boss.document().employee_prompt_control(session_id).reason
            {
                bail!("{reason}");
            }
            if let EmployeeControl::SetAccess { mode } = action {
                return self.control_employee_access(caller, session_id, mode, events);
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
                        EmployeeControl::Prompt { prompt, delivery, .. } => {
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
                let grants_changed = self.verify_employee_launches()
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
                EmployeeControl::Prompt { decision_summary: Some(summary), .. }
                | EmployeeControl::Steer { decision_summary: Some(summary), .. } => {
                    let summary = summary.trim();
                    anyhow::ensure!(!summary.is_empty(), "decision summary cannot be empty");
                    self.actor_blocker_decision(caller, session_id, summary)?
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
                EmployeeControl::Prompt { prompt, delivery, .. } => {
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
                EmployeeControl::Steer { prompt, job_title, .. } => {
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
                EmployeeControl::SetAccess { .. }
                | EmployeeControl::SetModel { .. }
                | EmployeeControl::SetPermissions { .. }
                | EmployeeControl::SetPersona { .. }
                | EmployeeControl::SetWorkspace { .. }
                | EmployeeControl::SetResources { .. }
                | EmployeeControl::SetPlan { .. }
                | EmployeeControl::SetPurpose { .. }
                | EmployeeControl::ApproveLocalWrites { .. }
                | EmployeeControl::StartNow => {
                    unreachable!("handled above")
                }
            }
            self.post_actor_blocker_decision(decision)?;
            Ok(BossResult::Saved)
        })
    }

    pub(super) fn employee_snapshot(
        &self,
        id: Uuid,
    ) -> anyhow::Result<Option<waku_protocol::boss::EmployeeRuntimeSnapshot>> {
        let Some(mut session) = self
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|s| s.id == id)
            .cloned()
        else {
            return Ok(None);
        };
        self.task_store.hydrate(&mut session)?;
        let activities = session
            .transcript_blocks
            .iter()
            .rev()
            .flat_map(|block| block.activities.iter().rev())
            .filter(|activity| activity.reasoning.is_none());
        let recent_activity = activities
            .clone()
            .filter_map(|a| a.condensed_text(320))
            .take(5)
            .collect();
        let mut recent_files = Vec::new();
        for change in activities.flat_map(|a| &a.file_changes) {
            if !recent_files.contains(&change.path) {
                recent_files.push(change.path.clone());
                if recent_files.len() == 20 {
                    break;
                }
            }
        }
        let last_update = session
            .messages
            .iter()
            .rev()
            .find(|m| !m.hidden && m.role == crate::model::MessageRole::Assistant)
            .map(|m| crate::model::truncate_chars(m.visible_content(), 600));
        let access_mode = self.boss.employee_including_retired(id)
            .filter(|employee| employee.work_goal == waku_protocol::boss::EmployeeGoal::Assistant)
            .map_or(session.runtime_mode, |employee| {
                if employee.assistant_full_access() {
                    crate::model::RuntimeMode::FullAccess
                } else {
                    crate::model::RuntimeMode::Ask
                }
            });
        Ok(Some(waku_protocol::boss::EmployeeRuntimeSnapshot {
            status: session.status,
            updated_at: session.updated_at,
            access_mode,
            workspace: session.workspace,
            context_usage: session.context_usage,
            queued_prompts: session.queued_messages.len(),
            open_turn: self.agent.has_open_turn(id),
            recent_activity,
            recent_files,
            last_update,
        }))
    }

    fn control_employee_access(
        &self,
        caller: Option<Uuid>,
        id: Uuid,
        mode: crate::model::RuntimeMode,
        events: &EventSink,
    ) -> anyhow::Result<BossResult> {
        use waku_protocol::boss::EmployeeLifecycle;
        anyhow::ensure!(
            caller.is_none_or(|c| self.boss.is_boss(c) || self.boss.is_chat_coordinator(c)),
            "only the Boss or a human can change employee access"
        );
        anyhow::ensure!(
            self.chain_binding(id).is_none(),
            "chain employee access is fixed"
        );
        let lifecycle = self.runtime_lifecycles.session(id);
        let _owner = lifecycle.lock();
        let employee = self.boss.employee(id).context("employee unavailable")?;
        anyhow::ensure!(
            employee.work_goal != waku_protocol::boss::EmployeeGoal::Assistant,
            "Assistant access is fixed by the original send. Send a new request to change it"
        );
        anyhow::ensure!(
            !self.verify_employee_launches() || mode == crate::model::RuntimeMode::Auto,
            "verified employees require Auto access"
        );
        anyhow::ensure!(
            matches!(
                employee.lifecycle(),
                EmployeeLifecycle::Queued | EmployeeLifecycle::Working
            ) && !employee.workspace_transition
                && !employee.cancelled,
            "employee is not ready for an access change"
        );
        let mut state = self.task_state.lock();
        let session = state.session_mut(id).context("employee session missing")?;
        self.task_store.hydrate(session)?;
        let previous = session.runtime_mode;
        if previous == mode {
            return Ok(BossResult::Saved);
        }
        let interrupted = self.agent.has_open_turn(id);
        session.runtime_mode = mode;
        session.updated_at = crate::model::unix_time();
        state.mark_session_dirty(id);
        if let Err(error) = self.task_store.save(&mut state) {
            if let Some(session) = state.session_mut(id) {
                session.runtime_mode = previous;
            }
            return Err(error.into());
        }
        drop(state);
        // Retire the old driver even when idle. A provider can cache access
        // policy at launch and must never continue under the previous grant.
        let removed = self.remove_runtime(id, None, false);
        drop_detached(removed);
        if interrupted {
            record_daemon_interrupt(&self.task_state, &self.task_store, id, None)?;
            self.queue_agent_prompt_hidden(
                id,
                "Your access mode changed. Verify partial work and continue the same assignment."
                    .into(),
                caller,
                events,
            )
            .context("access changed but the employee could not resume")?;
        }
        Ok(BossResult::Saved)
    }

    fn actor_blocker_decision(
        &self,
        caller: Option<Uuid>,
        employee: Uuid,
        summary: &str,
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
            let mut message = Message::new_for_turn(MessageRole::System, summary, turn);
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
            && self
                .boss
                .record_chat_decision(*employee, message.id, &message.content)?
            && let Some(chat) = self.boss.identity_and_session().1
            && chat != boss
        {
            // A coordinator's decision belongs in the visible chat, but must
            // never count as an action by an unrelated turn running there.
            let mut visible = message.clone();
            visible.turn_id = None;
            self.publish_boss_chat_message(chat, visible)?;
        }
        self.publish_boss_chat_message(boss, message)
    }

    /// `control`'s `setWorkspace` action: one operation that stops the
    /// employee's running turn, rebinds the session — `local` returns it
    /// to the project's primary checkout, `worktree` forks a fresh
    /// daemon-managed worktree off `base_branch` — and resumes the same
    /// transcript there. Every fallible step runs before the turn is
    /// touched, so a failure leaves the employee running in its old
    /// workspace rather than stopped between the two.
    fn control_employee_workspace(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        workspace: AgentWorkspace,
        base_branch: Option<String>,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        self.boss.require_active(session_id)?;
        anyhow::ensure!(
            workspace != AgentWorkspace::Local || !self.verify_employee_launches(),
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
        if matches!(workspace, AgentWorkspace::Adopt | AgentWorkspace::Existing) {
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
            AgentWorkspace::Adopt | AgentWorkspace::Existing => {
                unreachable!("existing checkout selection is rejected above")
            }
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
            ticket.local_write_approved = None;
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
