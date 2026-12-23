//! A ticket records intent. Only a live provider reply plus the Git allocation
//! check can release an employee prompt. A previous generation never suffices.
use super::*;
use waku_protocol::boss::{
    BossEmployee, EmployeeCheck, EmployeeGoal, EmployeeLifecycle, SummonTicket,
    VerifiedEmployeeRuntime,
};

const ISOLATION: &str = "Employee requires a daemon-managed Git worktree. Preserve the old checkout and assign a managed worktree before retrying";
const AUTO: &str = "Cannot verify Auto. Enable a compatible local Codex provider and retry";

// Never put raw stderr, paths or provider payloads in a durable failure.
pub(super) fn failure_reason(error: &anyhow::Error) -> String {
    let reason = error.chain().find_map(|cause| {
        let text = cause.to_string();
        let known = [
            AUTO, ISOLATION, "Cannot verify Auto.", "Cannot verify employee Auto",
            "Base revision unavailable.", "Cannot allocate a managed worktree.",
            "Managed worktree does not match", "Blocked before execution.",
            "Assistant grants exceed", "Runtime differs from",
            "Codex opened a different directory.", "Codex did not confirm",
            "Employee settings or workspace changed", "Employee access must be Auto",
        ];
        if text.starts_with("model ") || text.starts_with("reasoning effort is not supported") {
            return Some("Select a model and effort supported by this provider".to_owned());
        }
        known.iter().any(|prefix| text.starts_with(prefix)).then_some(text)
    }).unwrap_or_else(|| "Cannot verify employee launch. Check the project, managed worktree and local Codex connection before retrying".into());
    format!("No new work authorized. {reason}")
}

fn read_only(employee: &BossEmployee) -> bool {
    employee.work_goal == EmployeeGoal::Assistant
        || employee.assignment_kind == waku_protocol::boss::PlanAssignmentKind::Research
}

fn check_record(employee: &BossEmployee, ticket: &SummonTicket) -> EmployeeCheck {
    EmployeeCheck {
        generation: ticket.generation,
        checked_at: crate::model::unix_time(),
        provider: ticket.provider,
        model: ticket.model.clone(),
        effort: ticket.reasoning_effort.clone(),
        read_only: read_only(employee),
        project: ticket.project.clone(),
        base: ticket.base_branch.clone(),
        verified: None,
        blocked: None,
    }
}

impl WakuBackend {
    pub(super) fn employee_requires_verification(&self, id: Uuid) -> bool {
        self.boss.require_verified_employees()
            || self
                .boss
                .employee_including_retired(id)
                .is_some_and(|employee| {
                    employee.work_goal == EmployeeGoal::Assistant
                        || employee
                            .ticket
                            .is_some_and(|ticket| ticket.require_verification)
                })
    }

    pub(super) fn check_employee_replacement(
        &self,
        id: Uuid,
        provider: ProviderKind,
        model: &str,
        effort: Option<String>,
    ) -> anyhow::Result<(String, Option<String>)> {
        let required = self.employee_requires_verification(id);
        let result = (|| {
            if required {
                self.employee_provider(provider)?;
                let (base, started) = self.ticket_base_for(id)?;
                if started {
                    self.check_employee_workspace(id, &base)?;
                }
            }
            self.validate_employee_model(provider, model, effort.clone())
        })();
        if required
            && let Err(error) = &result
            && let Some(employee) = self.boss.employee(id)
            && let Some(ticket) = &employee.ticket
        {
            let mut check = check_record(&employee, ticket);
            check.provider = provider;
            check.model = model.into();
            check.effort = effort;
            check.blocked = Some(format!(
                "Change rejected. {}. Previous configuration retained.",
                failure_reason(error)
            ));
            self.boss
                .update_employee_ticket(id, |ticket| ticket.checks.push(check))?;
        }
        result
    }

    pub(super) fn employee_provider(&self, provider: ProviderKind) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(
            provider == ProviderKind::Codex
                && !self.settings.get().disabled_providers.contains(&provider),
            AUTO
        );
        self.provider_binary(provider).map_err(|_| anyhow!(AUTO))
    }

    pub(super) fn check_employee_workspace(
        &self,
        id: Uuid,
        ticket: &SummonTicket,
    ) -> anyhow::Result<(PathBuf, String, String)> {
        let (project, workspace, claimed) = {
            let state = self.task_state.lock();
            let session = state
                .sessions
                .iter()
                .find(|s| s.id == id)
                .context(ISOLATION)?;
            let project = state
                .projects
                .iter()
                .find(|p| p.id == session.project_id)
                .context(ISOLATION)?;
            let claimed = state.sessions.iter().any(|other| other.id != id &&
                matches!(&other.workspace,SessionWorkspace::Worktree {path,adopted_by:None,..} if Some(path.as_path()) == session.workspace.path()));
            (project.path.clone(), session.workspace.clone(), claimed)
        };
        let SessionWorkspace::Worktree {
            path,
            name,
            adopted_by: None,
            borrowed: false,
            ..
        } = workspace
        else {
            bail!(ISOLATION)
        };
        anyhow::ensure!(
            !claimed
                && matches!(
                    ticket.workspace,
                    Some(AgentWorkspace::Worktree | AgentWorkspace::Adopt)
                )
                && dunce::canonicalize(&project).context(ISOLATION)?
                    == dunce::canonicalize(&ticket.project).context(ISOLATION)?,
            ISOLATION
        );
        let head = crate::worktree::verify_employee_checkout(&project, &path, &name)
            .map_err(|_| anyhow!(ISOLATION))?;
        Ok((path, name, head))
    }

    pub(super) fn record_employee_failure(
        &self,
        employee: &BossEmployee,
        ticket: &SummonTicket,
        message: String,
    ) -> anyhow::Result<()> {
        let mut check = check_record(employee, ticket);
        check.blocked = Some(message);
        self.boss
            .update_employee_ticket(employee.session_id, |ticket| ticket.checks.push(check))
    }

    pub(super) fn verified_employee_driver(
        &self,
        employee: &BossEmployee,
        runtime_id: Uuid,
        options: DriverStartOptions,
        sender: driver::DriverEventSender,
    ) -> anyhow::Result<DriverHandle> {
        let id = employee.session_id;
        let ticket = employee
            .ticket
            .as_ref()
            .context("Missing admission ticket. Requeue the employee")?;
        let (path, managed_id, revision) = self.check_employee_workspace(id, ticket)?;
        let provider = self.employee_provider(ticket.provider)?;
        anyhow::ensure!(
            matches!(
                employee.lifecycle(),
                EmployeeLifecycle::Dispatching | EmployeeLifecycle::Working
            ) && options.binary == provider
                && options.cwd == path
                && options.mode == crate::model::RuntimeMode::Auto
                && options.model.as_ref() == Some(&ticket.model)
                && options.reasoning_effort == ticket.reasoning_effort,
            "Runtime differs from the employee ticket. Requeue with Auto and the requested model and effort"
        );
        let mut check = check_record(employee, ticket);
        let grants = &employee.permissions;
        let computer_use = options.computer_use_runtime.is_some();
        anyhow::ensure!(
            employee.work_goal != EmployeeGoal::Assistant
                || (!computer_use
                    && !employee.boss_authority
                    && !grants.summon_employees
                    && !grants.computer_use
                    && grants.bucket_ids.is_empty()
                    && grants.integration_ids.is_empty()),
            "Assistant grants exceed read-only access. Remove extra grants before retrying"
        );
        let source = if options.provider_cursor.is_some() {
            "Codex thread/resume"
        } else {
            "Codex thread/start"
        };
        // Prompt delivery can occur long after launch. The adapter runs this
        // guard on its writer thread just before releasing text to Codex.
        let boss = self.boss.clone();
        let settings = self.settings.clone();
        let project = PathBuf::from(&ticket.project);
        let checkout = path.clone();
        let name = managed_id.clone();
        let generation = ticket.generation;
        let permissions = grants.clone();
        let state = self.task_state.clone();
        let expected_model = ticket.model.clone();
        let expected_effort = ticket.reasoning_effort.clone();
        let kind = employee.assignment_kind;
        let still_authorized = Box::new(move || {
            let authorized = boss.employee(id).is_some_and(|current| {
                let Some(ticket) = current.ticket.as_ref() else {
                    return false;
                };
                let latest = ticket
                    .checks
                    .iter()
                    .rev()
                    .find_map(|check| check.verified.as_ref());
                !current.cancelled
                    && !current.workspace_transition
                    && current.permissions == permissions
                    && current.assignment_kind == kind
                    && matches!(
                        current.lifecycle(),
                        EmployeeLifecycle::Working | EmployeeLifecycle::Dispatching
                    )
                    && ticket.generation == generation
                    && ticket.provider == ProviderKind::Codex
                    && ticket.model == expected_model
                    && ticket.reasoning_effort == expected_effort
                    && latest.is_some_and(|confirmed| confirmed.runtime_id == runtime_id)
            });
            let matching_session = state.lock().sessions.iter().any(|session| {
                session.id == id
                    && session.runtime_mode == crate::model::RuntimeMode::Auto
                    && session.provider == ProviderKind::Codex
                    && session.model.as_ref() == Some(&expected_model)
                    && session.reasoning_effort == expected_effort
                    && matches!(&session.workspace, SessionWorkspace::Worktree {
                        path, adopted_by: None, borrowed: false, ..
                    } if path == &checkout)
            });
            let valid = authorized
                && matching_session
                && !settings
                    .get()
                    .disabled_providers
                    .contains(&ProviderKind::Codex)
                && crate::worktree::verify_employee_checkout(&project, &checkout, &name).is_ok();
            if !valid
                && boss.employee(id).is_some_and(|employee| {
                    employee
                        .ticket
                        .as_ref()
                        .is_some_and(|ticket| ticket.generation == generation)
                        && !employee.cancelled
                        && matches!(
                            employee.lifecycle(),
                            EmployeeLifecycle::Working | EmployeeLifecycle::Dispatching
                        )
                        && !employee.workspace_transition
                })
            {
                let reason = "Employee stopped before sending more work. Restore its access and managed checkout, then retry.";
                if let Some(employee) = boss.employee(id)
                    && let Some(ticket) = employee.ticket.as_ref()
                {
                    let mut check = check_record(&employee, ticket);
                    check.blocked = Some(reason.into());
                    let _ = boss.update_employee_ticket(id, |ticket| ticket.checks.push(check));
                }
                let _ = boss.set_employee_blocker(id, reason.into());
            }
            valid
        });
        let (handle, effort) =
            driver::start_employee(options, sender, check.read_only, still_authorized)?;
        // The provider handshake can block. Re-read mutable facts before
        // handing the handle to the plan gate or any prompt sender.
        let current = self
            .boss
            .employee(id)
            .context("Employee removed during verification")?;
        anyhow::ensure!(
            current
                .ticket
                .as_ref()
                .is_some_and(|now| now.generation == ticket.generation
                    && now.provider == ticket.provider
                    && now.model == ticket.model
                    && now.reasoning_effort == ticket.reasoning_effort)
                && !current.cancelled
                && !current.expired()
                && current.permissions == *grants
                && current.assignment_kind == employee.assignment_kind
                && self.employee_provider(ticket.provider)? == provider
                && self.check_employee_workspace(id, ticket)?
                    == (path.clone(), managed_id.clone(), revision.clone()),
            "Employee settings or workspace changed during verification. Retry admission"
        );
        check.checked_at = crate::model::unix_time();
        check.verified = Some(VerifiedEmployeeRuntime {
            runtime_id,
            source: source.into(),
            provider: ticket.provider,
            model: ticket.model.clone(),
            effort,
            auto: true,
            workspace: path.display().to_string(),
            managed_id,
            revision,
            committed: None,
            submitted: None,
            landed: None,
            integrations: grants.integration_ids.len() as u32,
            memory_buckets: grants.bucket_ids.len() as u32,
            computer_use,
            delegation: grants.summon_employees,
        });
        self.boss
            .update_employee_ticket(id, |ticket| ticket.checks.push(check))?;
        Ok(handle)
    }

    pub(super) fn record_employee_commit(&self, employee: &BossEmployee) {
        let Some(ticket) = &employee.ticket else {
            return;
        };
        let Some(runtime) = ticket
            .checks
            .iter()
            .rev()
            .find_map(|check| check.verified.as_ref())
        else {
            return;
        };
        if runtime.committed.is_some() {
            return;
        }
        let Ok((cwd, _, head)) = self.check_employee_workspace(employee.session_id, ticket) else {
            return;
        };
        if crate::worktree::employee_head_advanced(&cwd, &runtime.revision, &head) {
            let _ = self
                .boss
                .update_employee_ticket(employee.session_id, |ticket| {
                    if let Some(entry) = ticket
                        .checks
                        .iter_mut()
                        .rev()
                        .find_map(|check| check.verified.as_mut())
                    {
                        entry.committed = Some(head);
                    }
                });
        }
    }

    pub(super) fn monitor_employee_access(&self) {
        let entries: Vec<_> = self
            .sessions
            .lock()
            .iter()
            .map(|(id, entry)| (*id, entry.runtime_id))
            .collect();
        for (id, runtime) in entries {
            let Some(employee) = self.boss.employee(id) else {
                continue;
            };
            if employee.lifecycle() != EmployeeLifecycle::Working
                || employee.workspace_transition
                || !self.employee_requires_verification(id)
            {
                continue;
            }
            let healthy = employee.ticket.as_ref().is_some_and(|ticket| {
                let verified = ticket
                    .checks
                    .iter()
                    .rev()
                    .find_map(|check| check.verified.as_ref());
                verified.is_some_and(|verified| {
                    verified.runtime_id == runtime
                        && self.task_state.lock().sessions.iter().any(|session| {
                            session.id == id
                                && session.runtime_mode == crate::model::RuntimeMode::Auto
                                && session.provider == ticket.provider
                                && session.model.as_ref() == Some(&ticket.model)
                                && session.reasoning_effort == ticket.reasoning_effort
                        })
                        && self.employee_provider(ticket.provider).is_ok()
                        && self
                            .check_employee_workspace(id, ticket)
                            .is_ok_and(|(path, name, _)| {
                                path == Path::new(&verified.workspace)
                                    && name == verified.managed_id
                            })
                })
            });
            if healthy {
                continue;
            }
            let lifecycle = self.runtime_lifecycles.session(id);
            let _owner = lifecycle.lock();
            if let Some(entry) = self.remove_runtime(id, Some(runtime), false) {
                drop_detached(Some(entry));
                let reason = "Employee stopped after access or worktree verification changed. Restore Codex and the managed checkout before resuming.";
                if let Some(ticket) = &employee.ticket {
                    let _ = self.record_employee_failure(&employee, ticket, reason.into());
                }
                let _ = self.boss.set_employee_blocker(id, reason.into());
                let _ = self.finish_boss_employee(
                    id,
                    false,
                    waku_protocol::boss::EmployeeSettle::LaunchFailed,
                );
            }
        }
    }
}
