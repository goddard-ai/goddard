use super::*;

/// Give projectless research the same verified worktree base as research in a
/// user project. Only an empty tree is committed in the daemon's Boss workspace.
fn ensure_projectless_assistant_base(workspace: &Path) -> anyhow::Result<String> {
    const BASE: &str = "refs/heads/assistant-base";
    let repo = match git2::Repository::open_ext(
        workspace,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&Path>(),
    ) {
        Ok(repo) => repo,
        Err(error) if error.code() == git2::ErrorCode::NotFound => {
            let mut options = git2::RepositoryInitOptions::new();
            options.no_reinit(true).external_template(false).initial_head("assistant-base");
            git2::Repository::init_opts(workspace, &options)?
        }
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        !repo.is_bare() && !repo.is_worktree()
            && repo.workdir().is_some_and(|workdir| workdir == workspace),
        "Boss Assistant base must be in the daemon workspace"
    );
    let revision = match repo.find_reference(BASE) {
        Ok(reference) => reference.peel_to_commit()?.id(),
        Err(error) if error.code() == git2::ErrorCode::NotFound
            && repo.find_reference("HEAD")?.symbolic_target()? == Some(BASE) =>
        {
            let signature = git2::Signature::now("Goddard", "workspace@goddard.invalid")?;
            let tree = repo.find_tree(repo.treebuilder(None)?.write()?)?;
            repo.commit(Some(BASE), &signature, &signature, "Initialize Assistant workspace", &tree, &[])?
        }
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        repo.find_commit(revision)?.tree()?.is_empty(),
        "Boss Assistant base must be empty"
    );
    Ok(revision.to_string())
}

#[cfg(test)]
#[test]
fn projectless_assistant_base_is_empty_and_reused() {
    let root = std::env::temp_dir().join(format!("boss-assistant-base-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    std::fs::write(root.join("private-note"), "do not include in employee workspace").unwrap();

    let revision = ensure_projectless_assistant_base(&root).unwrap();
    assert_eq!(ensure_projectless_assistant_base(&root).unwrap(), revision);
    let checkout = crate::worktree::create(&root, None, Some(&revision), false, &[]).unwrap();
    assert_eq!(crate::worktree::verify_employee_checkout(&root, &checkout.path, &checkout.name).unwrap(), revision);
    assert!(!checkout.path.join("private-note").exists());
    std::fs::remove_dir_all(root).unwrap();
}

impl WakuBackend {
    // ---- Summon queue: admission, dispatch, recovery ----

    /// Spawn the summon scheduler once — the worker every queue wake and
    /// the bounded reconciliation tick share. Nothing here holds
    /// `operation_lock`; admission decisions serialize through
    /// `BossService::update` and the broker's authority lock.
    pub(super) fn start_summon_scheduler(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        if self.summon_scheduler_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let backend = Arc::downgrade(self);
        let wake = self.summon_wake.clone();
        let _ = std::thread::Builder::new()
            .name("summon-scheduler".into())
            .spawn(move || {
                let mut last_reminder_scan = 0u64;
                let mut last_access_check = 0u64;
                loop {
                    let Some(backend) = backend.upgrade() else {
                        return;
                    };
                    if backend.boss.is_active() {
                        backend.run_summon_scheduler();
                        let now = crate::model::unix_time();
                        if now >= last_access_check + 10 {
                            last_access_check = now;
                            backend.monitor_employee_access();
                        }
                        // Unattended-outcome reminders run on the queue's
                        // clock, throttled — eligibility turns purely on
                        // time, so a busy queue must not re-scan every pass.
                        if backend.boss.has_outcomes()
                            && now >= last_reminder_scan + OUTCOME_REMINDER_TICK
                        {
                            last_reminder_scan = now;
                            if let Err(error) = backend.deliver_outcome_reminders(now) {
                                eprintln!("could not deliver outcome reminders: {error:#}");
                            }
                        }
                    } else {
                        backend.deliver_pending_agent_prompts();
                    }
                    let queued = !backend.boss.pending_completion_reports().is_empty()
                        || backend.boss.identity_and_session().1.is_some()
                        || !backend.boss.queued_heads().is_empty()
                        || !backend.boss.pending_resource_updates().is_empty()
                        || !backend.agent_queue_targets().is_empty();
                    let (lock, condvar) = &*wake;
                    let mut signaled = lock.lock();
                    // Queued tickets get a bounded tick so broker-side changes
                    // no daemon event announces — a freed device, an external
                    // release — still reach the queue. An idle queue parks;
                    // outcome records keep it on the reminder cadence so a
                    // time-driven eligibility crossing still delivers.
                    let timeout = if queued {
                        SUMMON_RECONCILE_INTERVAL
                    } else if backend.boss.has_outcomes() {
                        std::time::Duration::from_secs(OUTCOME_REMINDER_TICK)
                    } else {
                        std::time::Duration::from_secs(3600)
                    };
                    // A wake that landed mid-pass already set the flag —
                    // honoring it before parking keeps the queue prompt.
                    if !*signaled {
                        condvar.wait_for(&mut signaled, timeout);
                    }
                    *signaled = false;
                }
            });
    }

    /// Retry durable incoming agent queues by recipient, even when the
    /// sender is unattributed or no longer in the employee roster.
    fn agent_queue_targets(&self) -> Vec<Uuid> {
        let candidates: Vec<_> = self
            .task_state
            .lock()
            .sessions
            .iter()
            .filter(|session| session.archived_at.is_none())
            .filter(|session| {
                session.queued_messages.iter().any(|message| {
                    message.is_agent_owned()
                        && !self.agent.queued_steer_pending(session.id, message.id)
                })
            })
            .map(|session| session.id)
            .collect();
        candidates
            .into_iter()
            .filter(|target| !self.memory_guard.paused(*target))
            .filter(|target| {
                use waku_protocol::boss_chat::RequestStatus;
                self.boss.chat_coordinator_status(*target).is_none_or(|status| {
                    matches!(status, RequestStatus::Active | RequestStatus::Blocked)
                })
            })
            .filter(|target| {
                // Admission and workspace moves own their continuation;
                // a parked queue must not revive a finished employee.
                self.boss
                    .employee_including_retired(*target)
                    .is_none_or(|employee| {
                        employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Working
                            && !employee.workspace_transition
                    })
            })
            .collect()
    }

    pub(super) fn deliver_pending_agent_prompts(&self) {
        let Ok(_admission) = self.idle_shutdown.enter() else {
            return;
        };
        let events = self.event_source.lock().clone();
        for target in self.agent_queue_targets() {
            if self.boss.is_boss(target) || self.session_quarantined(target) {
                continue;
            }
            // A user-stopped session keeps its parked queue — delivery
            // waits for the user's next prompt, not a scheduler tick.
            if self.agent.user_stopped(target) {
                continue;
            }
            let pending = self
                .task_state
                .lock()
                .sessions
                .iter()
                .find(|session| session.id == target && session.archived_at.is_none())
                .and_then(|session| {
                    let mut entries = session.queued_messages.iter().filter(|message| {
                        message.is_agent_owned()
                            && !self.agent.queued_steer_pending(target, message.id)
                    });
                    let first = entries.next()?;
                    let sender = match first.source {
                        crate::model::QueuedMessageSource::Agent { sent_by } => sent_by,
                        _ => None,
                    };
                    let plan_finalized = std::iter::once(first).chain(entries).any(|message| {
                        message.report_trigger.as_ref().is_some_and(|trigger| {
                            trigger.kind == crate::model::ReportTriggerKind::PlanFinalized
                        })
                    });
                    Some((first.id, sender, plan_finalized, session.active_turn_id().is_some()))
                });
            // Cancellation or another drain may have emptied the queue
            // since candidate selection. Never launch an empty recipient.
            let Some((queued_id, sender, plan_finalized, active_turn)) = pending else {
                continue;
            };
            // Ordinary tasks join reconciliation only at an idle boundary.
            // Managed reports retain their existing interrupt/parked-turn path.
            if !plan_finalized
                && !self.boss.is_managed(target)
                && (active_turn || self.agent.is_working(target))
            {
                continue;
            }
            if !plan_finalized
                && boss_notification_waiting(target, &self.agent, &self.boss, &self.task_state)
            {
                continue;
            }
            let waiting = sender.is_some_and(|sent_by| {
                employee_update_streaming(target, Some(sent_by), &self.agent, &self.boss)
            });
            if waiting && !plan_finalized {
                continue;
            }
            let result =
                self.ensure_queued_runtime(target, &events, Some(queued_id))
                    .and_then(|(runtime, driver)| {
                        if plan_finalized
                            && self.agent.has_open_turn(target)
                            && !driver.supports_steer()
                        {
                            self.agent.expect_daemon_interrupt(target);
                            driver.cancel();
                        }
                        self.drain_agent_queue(
                            target,
                            &driver,
                            &events.for_session(target, runtime),
                        )
                    });
            if let Err(error) = result {
                eprintln!("could not deliver pending agent prompts for {target}: {error:#}");
            }
        }
    }

    /// Batch by original coordinator so unrelated requests never share a
    /// reminder. The Boss session routes orphaned work to a background turn.
    pub(super) fn deliver_outcome_reminders(&self, now: u64) -> anyhow::Result<()> {
        let _admission = self.idle_shutdown.enter()?;
        let due = self.boss.scan_outcome_reminders(now)?;
        if due.is_empty() {
            return Ok(());
        }
        let document = self.boss.document();
        let mut batches = std::collections::BTreeMap::<Uuid, Vec<Uuid>>::new();
        for id in due {
            let Some(task) = document.outcomes.iter().find(|task| task.id == id) else {
                continue;
            };
            let coordinator = task.reminder_coordinator.or_else(|| {
                // Older records predate the explicit coordinator link.
                let first = task.assignments.first()?.session;
                document
                    .chat_requests
                    .iter()
                    .find(|request| request.employees.contains(&first))?
                    .coordinator_session
            });
            let target = coordinator.filter(|id| {
                self.boss.is_chat_coordinator(*id)
                    && self.session_active(*id)
                    && !self.agent.user_stopped(*id)
            });
            if let Some(session) = target.or(document.session_id) {
                batches.entry(session).or_default().push(id);
            }
        }
        let mut result = Ok(());
        for (session, ids) in batches {
            // A provider failure on one request must not starve the others.
            if let Err(error) = self.deliver_outcome_batch(&document, session, &ids, now) {
                result = Err(error);
            }
        }
        result
    }

    fn deliver_outcome_batch(
        &self,
        document: &waku_protocol::boss::BossState,
        session: Uuid,
        due: &[Uuid],
        now: u64,
    ) -> anyhow::Result<()> {
        let references: Vec<_> = due
            .iter()
            .filter_map(|id| document.outcomes.iter().find(|task| task.id == *id))
            .filter_map(|task| {
                Some(crate::model::OutcomeReminderTask {
                    task_id: task.id,
                    unattended_since: task.unattended_since?,
                    last_activity_at: task.last_activity_at,
                })
            })
            .collect();
        let Some(prompt) = outcome_reminder_prompt(document, &references, now) else {
            return Ok(());
        };
        let batch = outcome_reminder_batch(&document.outcomes, due);
        let events = self.event_source.lock().clone();
        let result = if self.message_landed(session, batch) {
            Ok(())
        } else {
            let mut message = crate::model::QueuedMessage::agent(prompt, None);
            message.id = batch;
            message.outcome_reminder = references;
            self.queue_agent_message(session, message, &events)
        };
        match result {
            Ok(()) => self.boss.mark_outcomes_reminded(due, now),
            Err(error) => {
                // The mirror lands before the delivery attempt, so an
                // error can leave the nudge durably queued — the parked
                // chip still drains through the ordinary queue, and
                // marking the batch keeps the next pass from enqueueing
                // another copy. Nothing landed means the reminder never
                // reached the queue and retries unmarked.
                if self.message_landed(session, batch) {
                    self.boss.mark_outcomes_reminded(due, now)?;
                }
                Err(error)
            }
        }
    }

    /// The host resource broker — or the test-rooted ledger a backend was
    /// pointed at.
    pub(crate) fn resource_broker(&self) -> anyhow::Result<crate::resource_broker::Broker> {
        match self.broker_root.lock().clone() {
            Some(root) => Ok(crate::resource_broker::Broker::at(root)),
            None => crate::resource_broker::Broker::host(),
        }
    }

    /// The surviving host pid anchoring this task's resource leases, when
    /// its recorded runtime link is attached under a live controller.
    pub(super) fn stable_anchor_pid(&self, session_id: Uuid) -> Option<u32> {
        #[cfg(unix)]
        {
            crate::stable_runtime::stable_anchor_pid(
                &self.task_store,
                &self.stable_controllers,
                session_id,
            )
        }
        #[cfg(not(unix))]
        {
            let _ = session_id;
            None
        }
    }

    /// Wake the scheduler for one dispatch pass — call after enqueueing a
    /// ticket, releasing a slot, or changing policy or a queued selection.
    /// Without a scheduler thread (as in tests before startup) the pass
    /// runs inline, so admissions still land before the op returns.
    pub(super) fn wake_summon_queue(&self) {
        if self
            .summon_scheduler_started
            .load(std::sync::atomic::Ordering::Acquire)
        {
            let (lock, condvar) = &*self.summon_wake;
            *lock.lock() = true;
            condvar.notify_all();
        } else {
            self.run_summon_scheduler();
        }
    }

    /// One full dispatch pass: every queued ticket attempts an atomic
    /// admission grant in priority/sequence order. A denied ticket records
    /// its wait reason and is skipped; later tickets still get an attempt.
    /// Repeat while progress is made so a released slot can admit another
    /// ticket without waiting for the next wakeup.
    pub(crate) fn run_summon_scheduler(&self) {
        let Ok(_admission) = self.idle_shutdown.enter() else {
            return;
        };
        if self.memory_guard.host_critical() {
            return;
        }
        // The boss document owns the policy; the broker's file follows it
        // when one was set — a crash between the two writes reconciles
        // here rather than dispatching under a stale host policy.
        if let Some(host) = self.boss.document().resource_policy.host
            && let Ok(broker) = self.resource_broker()
            && broker.policy().is_ok_and(|current| current != host)
            && let Err(error) = broker.set_policy(&host)
        {
            eprintln!("could not reconcile host resource policy: {error:#}");
        }
        self.deliver_pending_agent_prompts();
        self.retire_dispatch_notifications();
        self.deliver_wave_notifications();
        self.deliver_plan_blocker_notifications();
        self.drive_chains();
        loop {
            let heads = self.boss.queued_heads();
            let updates = self.boss.pending_resource_updates();
            if heads.is_empty() && updates.is_empty() {
                break;
            }
            let mut progressed = false;
            for employee in heads {
                match self.dispatch_queued_head(&employee) {
                    Ok(true) => progressed = true,
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!(
                            "summon dispatch for {} failed: {error:#}",
                            employee.session_id
                        );
                    }
                }
            }
            // Parked resource updates attempt after queued tickets — new
            // work sees capacity first; a granted update swaps in place
            // and its release may admit another ticket next round.
            for employee in updates {
                match self.try_resource_update(&employee) {
                    Ok(true) => progressed = true,
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!(
                            "resource update for {} failed: {error:#}",
                            employee.session_id
                        );
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        // Admission and wave notifications retain their existing order.
        // In particular, an inline wake during finish must release capacity
        // and resolve the wave before replaying that finish's report.
        for report in self.boss.pending_completion_reports() {
            if let Err(error) = self.deliver_completion_report(report) {
                eprintln!("could not deliver employee completion: {error:#}");
            }
        }
    }

    /// One parked resource update's admission try: the broker grants the
    /// new set under the parked id only when capacity outside the
    /// employee's own claims allows, then the ticket swaps to it
    /// atomically and the old claims release. A denied or stale attempt
    /// changes nothing — the employee keeps running on its current set.
    pub(super) fn try_resource_update(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
    ) -> anyhow::Result<bool> {
        let session_id = employee.session_id;
        let Some(ticket) = employee.ticket.clone() else {
            return Ok(false);
        };
        let (Some(resources), Some(reservation_id)) =
            (ticket.pending_resources.clone(), ticket.pending_reservation)
        else {
            return Ok(false);
        };
        let attempt = self.resource_broker().and_then(|broker| {
            broker.try_admission(
                session_id,
                reservation_id,
                resources,
                employee.job_title.clone(),
                self.admission_claim(&ticket),
            )
        });
        let attempt = match attempt {
            Ok(attempt) => attempt,
            Err(error) => {
                self.boss.record_blocked(
                    session_id,
                    vec![waku_protocol::boss::AdmissionBlocker::HostResources {
                        detail: format!("{error:#}"),
                    }],
                )?;
                return Ok(false);
            }
        };
        if !attempt.granted {
            self.boss.record_blocked(session_id, attempt.blockers)?;
            return Ok(false);
        }
        match self
            .boss
            .apply_resource_update(session_id, reservation_id)?
        {
            (true, stale_reservation) => {
                if let Some(stale) = stale_reservation
                    && let Ok(broker) = self.resource_broker()
                {
                    broker.release_admission(session_id, stale);
                }
                // The launch-time shim bakes the reservation id — rewrite
                // it so the employee's next `resource` call borrows from
                // the new set. Provider processes that carry the id in
                // their own environment keep the old one until relaunch.
                match self
                    .agent_launch_env(session_id)
                    .and_then(|env| crate::agent::write_session_shim(&env))
                {
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("could not refresh the session shim for {session_id}: {error:#}");
                    }
                }
                Ok(true)
            }
            (false, _) => {
                // Superseded, requeued, or finished while the grant was in
                // flight — drop the claims it just took.
                if let Ok(broker) = self.resource_broker() {
                    broker.release_admission(session_id, reservation_id);
                }
                Ok(false)
            }
        }
    }

    /// The model-slot claim one admission attempt carries — the ticket's
    /// provider and concrete model against the boss-set limits, burst
    /// allowed only when the ticket says so.
    pub(super) fn admission_claim(
        &self,
        ticket: &waku_protocol::boss::SummonTicket,
    ) -> waku_protocol::resources::AdmissionClaim {
        // An explicit human interaction is outside autonomous model caps for
        // this generation. It still counts against other model admissions and
        // claims its complete hardware set through the same broker transaction.
        let rule = (!ticket.human_interaction)
            .then(|| self.boss.model_limit(ticket.provider, &ticket.model))
            .flatten();
        waku_protocol::resources::AdmissionClaim {
            daemon: self.boss.document().identity.id,
            provider: ticket.provider.id().to_owned(),
            model: ticket.model.clone(),
            live_limit: rule
                .as_ref()
                .map(|rule| rule.live_limit)
                .unwrap_or(u32::MAX),
            hard_cap: rule.as_ref().map(|rule| rule.hard_cap).unwrap_or(u32::MAX),
            // A committed "start now" is the summon-time `allow_burst`
            // applied post-hoc — burst slots up to `hard_cap`, never past
            // it — plus leave to jump ahead of parked resource waiters.
            allow_burst: ticket.allow_burst || ticket.force_start,
            skip_wait_order: ticket.force_start,
        }
    }

    /// Try one head-of-line ticket: atomic model+resource grant through
    /// the broker, then the persisted launch outside every lock. A grant
    /// the state transition rejects is released immediately — stale
    /// generation, cancelled ticket.
    pub(super) fn dispatch_queued_head(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
    ) -> anyhow::Result<bool> {
        if let Err(error) = self.memory_guard.check_admission(employee.session_id) {
            // A held fence denies like any capacity check — the ticket
            // records the same truthful reason instead of waiting blank.
            self.boss.record_blocked(
                employee.session_id,
                vec![waku_protocol::boss::AdmissionBlocker::HostResources {
                    detail: format!("{error:#}"),
                }],
            )?;
            return Ok(false);
        }
        let lifecycle = self.runtime_lifecycles.session(employee.session_id);
        let _owner = lifecycle.lock();
        // Scheduler heads are snapshots taken before acquiring this lock.
        // A queued setModel can have committed a new selection meanwhile.
        // Admission and launch must use the same authoritative ticket.
        let Some(employee) = self.boss.employee(employee.session_id) else {
            return Ok(false);
        };
        if employee.lifecycle() != waku_protocol::boss::EmployeeLifecycle::Queued {
            return Ok(false);
        }
        let employee = &employee;
        let Some(ticket) = employee.ticket.clone() else {
            return Ok(false);
        };
        let session_id = employee.session_id;
        // Unstarted shells are memory-only. Absence after restart is not a
        // cancellation: reconstruct from the durable accepted ticket. Explicit
        // removal and archive still fence dispatch, including stale snapshots.
        let shell = self
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.archived_at.is_some());
        if employee.cancelled
            || shell == Some(true)
            || self.removed_session_ids.lock().contains(&session_id)
        {
            self.stop_queued_employee(session_id)?;
            return Ok(true);
        }
        let chain_project = match self.chain_employee_project(employee) {
            Ok(project) => project,
            Err(error) => {
                self.boss
                    .set_employee_blocker(session_id, format!("{error:#}"))?;
                self.finish_boss_employee(
                    session_id,
                    false,
                    waku_protocol::boss::EmployeeSettle::LaunchFailed,
                )?;
                return Ok(true);
            }
        };
        if chain_project.is_none() {
            // A persisted session shell can outlive its checkout.
            let project = dunce::canonicalize(Path::new(&ticket.project)).ok();
            let Some(project) = project else {
                self.stop_queued_employee(session_id)?;
                return Ok(true);
            };
            if shell.is_none()
                && !self
                    .task_state
                    .lock()
                    .projects
                    .iter()
                    .any(|entry| dunce::canonicalize(&entry.path).is_ok_and(|path| path == project))
            {
                self.stop_queued_employee(session_id)?;
                return Ok(true);
            }
        }
        if shell.is_none() {
            self.restore_employee_shell(employee, &ticket)?;
        }
        if ticket.local_write_approved == Some(false) {
            self.boss.record_blocked(
                session_id,
                vec![waku_protocol::boss::AdmissionBlocker::OutcomeWait {
                    detail: "Waiting for human approval of local edits in the employee chat".into(),
                }],
            )?;
            return Ok(false);
        }
        // A chain-bound ticket may only launch while its attempt still
        // waits for a dispatcher — a pause/cancel landed meanwhile, or a
        // newer attempt superseded it, ends the stale admission here.
        match chain_exec::chain_binding(&self.boss, session_id) {
            Some(chain_exec::ChainBinding::Current {
                status: waku_protocol::chains::StepStatus::Queued,
                chain_status: waku_protocol::chains::ChainStatus::Queued,
                ..
            })
            | None => {}
            Some(_) => {
                self.stop_queued_employee(session_id)?;
                return Ok(true);
            }
        }
        // A requeue behind an already-started session is a revival, not
        // a first dispatch: the assignment's scope gates settled when it
        // first admitted, so a since-closed outcome cannot strand the
        // prompts that re-admitted the record.
        let revival = self.employee_session_started(session_id);
        let binding_check = if revival {
            self.boss.validate_revived_plan_binding(employee)
        } else {
            self.boss.validate_plan_binding(employee)
        };
        if let Err(error) = binding_check {
            self.record_queued_plan_failure(employee, error.clone())?;
            self.boss.record_blocked(
                session_id,
                vec![waku_protocol::boss::AdmissionBlocker::Plan { error }],
            )?;
            return Ok(false);
        }
        // An unresolved Employee base holds the ticket rather than
        // dispatching under a persona the reconciler could not identify —
        // the human's choice in Persona settings clears the wait.
        if !self.boss.employee_base_resolved() {
            self.boss.record_blocked(
                session_id,
                vec![waku_protocol::boss::AdmissionBlocker::EmployeeBase {
                    detail: "waiting for the human to choose the Employee base in Persona settings"
                        .to_owned(),
                }],
            )?;
            return Ok(false);
        }
        // A linked assignment holds at the queue head until its readiness
        // lands — the finishing assignment waits on settled siblings
        // and handoff decisions, an ordinary one on its prerequisites.
        // Readiness orders a first dispatch only; a revival already began
        // the assignment, so a settled outcome cannot strand its parked
        // prompts. Each pass re-evaluates; the hold reads as ordinary
        // Waiting work.
        if !revival && !self.boss.assignment_ready(employee) {
            self.boss.record_blocked(
                session_id,
                vec![waku_protocol::boss::AdmissionBlocker::OutcomeWait {
                    detail: if employee
                        .assignment
                        .as_ref()
                        .is_some_and(|assignment| assignment.finishes_outcome)
                    {
                        "waiting for the outcome's remaining work and handoff decisions".to_owned()
                    } else {
                        "waiting on prerequisite assignments".to_owned()
                    },
                }],
            )?;
            return Ok(false);
        }
        let claim = self.admission_claim(&ticket);
        // The reservation key is stable per generation, so a retry after a
        // lost response or a restart re-issues instead of double-claiming.
        let reservation_id = Uuid::from_u128(session_id.as_u128() ^ u128::from(ticket.generation));
        let attempt = self.resource_broker().and_then(|broker| {
            broker.try_admission(
                session_id,
                reservation_id,
                ticket.resources.clone(),
                employee.job_title.clone(),
                claim,
            )
        });
        let attempt = match attempt {
            Ok(attempt) => attempt,
            Err(error) => {
                // Validation-level failures mean the accepted set became
                // impossible — hold the ticket pending with the reason
                // until it is edited, canceled, or policy changes.
                self.boss.record_blocked(
                    session_id,
                    vec![waku_protocol::boss::AdmissionBlocker::HostResources {
                        detail: format!("{error:#}"),
                    }],
                )?;
                return Ok(false);
            }
        };
        if !attempt.granted {
            self.boss.record_blocked(session_id, attempt.blockers)?;
            return Ok(false);
        }
        let dispatching = self.boss.mark_dispatching(
            session_id,
            ticket.generation,
            Some(reservation_id),
            revival,
        );
        let dispatching = match dispatching {
            Ok(marked) => marked,
            Err(error) => {
                if let Ok(broker) = self.resource_broker() {
                    broker.release_admission(session_id, reservation_id);
                }
                if let Some(error) = error.downcast_ref::<waku_protocol::boss::PlanContractError>()
                {
                    self.record_queued_plan_failure(employee, error.clone())?;
                    self.boss.record_blocked(
                        session_id,
                        vec![waku_protocol::boss::AdmissionBlocker::Plan {
                            error: error.clone(),
                        }],
                    )?;
                    return Ok(false);
                }
                return Err(error);
            }
        };
        if !dispatching {
            // A stop or re-admission settled the generation mid-grant —
            // drop the claims; nobody else will.
            if let Ok(broker) = self.resource_broker() {
                broker.release_admission(session_id, reservation_id);
            }
            return Ok(false);
        }
        // Dispatch began — the attempt records it before the provider
        // launch, so a launch error and a Working confirmation read in
        // order. A control landing mid-dispatch rejects the observation;
        // the grant releases and nothing launches.
        if let Some(chain_exec::ChainBinding::Current {
            chain_id,
            attempt_id,
            definition_version,
            dispatch_id,
            ..
        }) = chain_exec::chain_binding(&self.boss, session_id)
            && chain_exec::observe_quiet(
                &self.boss,
                chain_id,
                attempt_id,
                definition_version,
                dispatch_id,
                chain_exec::OBSERVE_STARTING,
                waku_boss::chains::ChainObservation::Starting,
            )
            .is_err()
        {
            let _ = self.boss.mark_cancelled(session_id);
            self.finish_boss_employee(
                session_id,
                false,
                waku_protocol::boss::EmployeeSettle::Stopped,
            )?;
            return Ok(true);
        }
        // Preserve the prior selection and cursor if the replacement cannot
        // prove its configuration. No prompt reaches a rejected replacement.
        let mut previous = None;
        let dispatch = (|| {
            if self.verify_employee_launches() {
                let mut state = self.task_state.lock();
                let session = state
                    .sessions
                    .iter_mut()
                    .find(|s| s.id == session_id)
                    .context("Missing employee shell")?;
                self.task_store.hydrate(session)?;
                previous = (session.has_started()
                    && (session.provider != ticket.provider
                        || session.model.as_ref() != Some(&ticket.model)
                        || session.reasoning_effort != ticket.reasoning_effort))
                    .then(|| session.clone());
            }
            self.dispatch_employee(employee, &ticket)
        })();
        match dispatch {
            Ok(resumed) => {
                if !self.boss.mark_working(session_id, ticket.generation)? {
                    // Stopped or re-admitted while the launch ran — the
                    // finish path already reclaimed the slot; tear down
                    // the runtime this launch just started.
                    let removed = self.remove_runtime(session_id, None, false);
                    drop_detached(removed);
                    return Ok(false);
                }
                // Confirmed execution reports its real checkout and base —
                // the attempt's durable `startingRevision`, never the
                // intended one.
                if let Some(chain_exec::ChainBinding::Current {
                    chain_id,
                    attempt_id,
                    definition_version,
                    dispatch_id,
                    ..
                }) = chain_exec::chain_binding(&self.boss, session_id)
                    && let (Some(workspace), Some(revision)) =
                        self.chain_workspace_revision(session_id, &ticket)
                {
                    let _ = chain_exec::observe_quiet(
                        &self.boss,
                        chain_id,
                        attempt_id,
                        definition_version,
                        dispatch_id,
                        chain_exec::OBSERVE_WORKING,
                        waku_boss::chains::ChainObservation::Working {
                            starting_revision: revision,
                            workspace,
                        },
                    );
                }
                if resumed {
                    // The envelope parked in the daemon queue while the
                    // ticket was dispatching — drain it in order now that
                    // the record reads working. Delivery events belong to
                    // the session's runtime sink: emitted on the root source
                    // they target `(nil, nil)`, fail the hub's active-runtime
                    // check, and never reach the journal or attached clients.
                    let events = self.event_source.lock().clone();
                    let (runtime_id, driver) = self.ensure_agent_runtime(session_id, &events)?;
                    let sink = events.for_session(session_id, runtime_id);
                    self.drain_agent_queue(session_id, &driver, &sink)?;
                }
                // The envelope has been adopted — the transcript owns it
                // now, and a later requeue must not replay it.
                let _ = self.boss.clear_employee_prompt_queue(session_id);
                Ok(true)
            }
            Err(error) => {
                drop_detached(self.remove_runtime(session_id, None, false));
                if let Some(previous) = previous {
                    self.boss.update_employee_ticket(session_id, |ticket| {
                        ticket.provider = previous.provider;
                        if let Some(model) = &previous.model {
                            ticket.model = model.clone();
                        }
                        ticket.reasoning_effort = previous.reasoning_effort.clone();
                        ticket.service_tier = previous.service_tier.clone();
                    })?;
                    let mut state = self.task_state.lock();
                    if let Some(session) = state.sessions.iter_mut().find(|s| s.id == session_id) {
                        *session = previous;
                        state.mark_session_dirty(session_id);
                        self.task_store.save(&mut state)?;
                    }
                }
                let error = if self.verify_employee_launches() {
                    let reason = employee_admission::failure_reason(&error);
                    self.record_employee_failure(employee, &ticket, reason.clone())?;
                    anyhow!(reason)
                } else {
                    error
                };
                let _ = record_boss_event(
                    &self.task_state,
                    &self.task_store,
                    session_id,
                    &DriverEvent::Error(format!("Employee launch failed: {error:#}")),
                );
                // `dispatching -> expired`: the blocker rides the finish
                // report so the supervisor hears why the job died, and the
                // summon RPC surfaces an immediate failure as an error.
                let _ = self
                    .boss
                    .set_employee_blocker(session_id, format!("Employee launch failed: {error:#}"));
                self.finish_boss_employee(
                    session_id,
                    false,
                    waku_protocol::boss::EmployeeSettle::LaunchFailed,
                )?;
                Ok(true)
            }
        }
    }

    /// Whether the employee's session already ran — the read that marks a
    /// requeued ticket as a revival rather than a first dispatch. Stored
    /// sessions and hydrated transcripts count; an unstarted shell or a
    /// missing record does not.
    fn employee_session_started(&self, session_id: Uuid) -> bool {
        self.task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == session_id && session.has_started())
    }

    /// The persisted launch for a granted ticket. Fresh summons adopt the
    /// envelope — assignment plus every prompt parked while queued — onto
    /// the shell and start the provider; re-admitted employees (revival,
    /// setModel) park one ordered envelope so the caller can drain it in
    /// order once `mark_working` lands. Deferred launch revalidates the
    /// mutable parts: the project path and the worktree fork happen now,
    /// not at admission. Returns `true` when the session resumed rather
    /// than cold-started.
    pub(super) fn dispatch_employee(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        ticket: &waku_protocol::boss::SummonTicket,
    ) -> anyhow::Result<bool> {
        let session_id = employee.session_id;
        let required = self.verify_employee_launches();
        if required {
            anyhow::ensure!(
                matches!(
                    ticket.workspace,
                    Some(
                        AgentWorkspace::Worktree | AgentWorkspace::Adopt | AgentWorkspace::Existing
                    )
                ) || employee_admission::local_access_allowed(employee.work_goal, ticket),
                "Blocked before execution. Allocate a daemon-managed Git worktree"
            );
            self.employee_provider(ticket.provider)?;
        }
        self.verify_local_retry_dispatch(session_id)?;
        self.consume_transferred_prompts(session_id)?;
        let current = self
            .boss
            .employee(session_id)
            .ok_or_else(|| anyhow!("employee is missing"))?;
        if self.employee_session_started(session_id) {
            self.boss.validate_revived_plan_binding(&current)?;
        } else {
            self.boss.validate_plan_binding(&current)?;
        }
        anyhow::ensure!(
            current.plan_binding == employee.plan_binding,
            "assignment binding changed before dispatch"
        );
        let events = self.event_source.lock().clone();
        if !self
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == session_id)
        {
            self.restore_employee_shell(&current, ticket)?;
        }
        let started = {
            let mut state = self.task_state.lock();
            let index = state
                .sessions
                .iter()
                .position(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            self.task_store.hydrate(&mut state.sessions[index])?;
            state.sessions[index].has_started()
        };
        if required {
            if started {
                self.check_employee_workspace(session_id, ticket)?;
            }
            drop_detached(self.remove_runtime(session_id, None, false));
        }
        if started {
            let document = self.boss.document();
            let chain_context = document.chains.iter().find_map(|chain| {
                let step = &chain.steps[chain.current_step];
                let attempt = step.attempts.last()?;
                (attempt.employee_id == Some(session_id) && step.attempts.len() > 1)
                    .then(|| self.compose_chain_prompt(chain, chain.current_step, attempt, None))
            });
            // A requeue (a setModel reticket, a prompt-parked revival) can
            // carry a selection the session record predates — the ticket is
            // the committed target, so provider/model/effort sync here and
            // the relaunched runtime actually runs the admitted pair.
            {
                let mut state = self.task_state.lock();
                let session = state
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == session_id)
                    .ok_or_else(|| anyhow!("employee session is missing"))?;
                self.task_store.hydrate(session)?;
                if session.provider != ticket.provider {
                    // The live cursor belongs to the provider being left —
                    // a foreign one fails the target's launch — so it
                    // suspends with the transcript boundary, and the
                    // target's own suspended conversation resumes when the
                    // session has one.
                    let from = session.provider;
                    if let Some(cursor) = session.provider_cursor.take() {
                        let boundary = session.transcript_boundary();
                        match session
                            .suspended_provider_sessions
                            .iter_mut()
                            .find(|entry| entry.provider == from)
                        {
                            Some(entry) => {
                                entry.cursor = cursor;
                                entry.boundary = boundary;
                            }
                            None => session.suspended_provider_sessions.push(
                                crate::model::SuspendedProviderSession {
                                    provider: from,
                                    cursor,
                                    boundary,
                                },
                            ),
                        }
                    }
                    session.provider_cursor = session
                        .suspended_provider_sessions
                        .iter()
                        .position(|entry| entry.provider == ticket.provider)
                        .map(|index| session.suspended_provider_sessions.remove(index).cursor);
                    // These belong to the previous provider's process.
                    session.provider_session_id = None;
                    session.agent_preset = None;
                    session.available_commands.clear();
                    session.context_usage = None;
                    session.thread_goal = None;
                    session.push_notice_message(
                        crate::model::MessageRole::System,
                        tr!(
                            "transcript.provider_switched",
                            from = from.display_name(),
                            to = ticket.provider.display_name()
                        ),
                        crate::model::TranscriptNotice::ProviderSwitched {
                            from,
                            to: ticket.provider,
                            restarted: false,
                        },
                    );
                    // The fresh provider thread knows nothing it has not
                    // been told — the transcript read and the untouched
                    // workspace are its recovery surface.
                    session.pending_provider_context = Some(format!(
                        "This session moved from {} to {} — the {} side holds none of the earlier \
                         conversation. This task's transcript so far is readable with \
                         `goddard-agent read`; the workspace still holds whatever work was committed \
                         or left on disk.",
                        from.display_name(),
                        ticket.provider.display_name(),
                        ticket.provider.display_name()
                    ));
                } else if session.model.as_deref() != Some(ticket.model.as_str()) {
                    session.push_notice_message(
                        crate::model::MessageRole::System,
                        tr!(
                            "transcript.model_switched",
                            from = session.model.as_deref().unwrap_or_default(),
                            to = ticket.model.as_str()
                        ),
                        crate::model::TranscriptNotice::Status {
                            kind: crate::model::TranscriptNoticeStatus::ModelSwitched,
                        },
                    );
                }
                if required {
                    session.runtime_mode = employee.verified_runtime_mode();
                }
                if session.provider != ticket.provider
                    || session.model.as_ref() != Some(&ticket.model)
                {
                    session.context_window = None;
                    session.service_tier = ticket.service_tier.clone();
                    session.auto_route = false;
                    session.route_decision = None;
                }
                session.provider = ticket.provider;
                session.model = Some(ticket.model.clone());
                session.reasoning_effort = ticket.reasoning_effort.clone();
                if let Some(context) = chain_context {
                    let previous = session.pending_provider_context.take().unwrap_or_default();
                    session.pending_provider_context = Some(format!(
                        "{previous}\n\nThe user resumed this employee. This is a new chain attempt; use the following attempt identity instead of earlier instructions.\n{context}"
                    ));
                }
                // The shell keeps its last admission's terminal status past
                // requeue — a failed verdict would ride the sidebar row
                // through dispatch until the next prompt lands, so the
                // record reads connecting while the new turn spins up.
                session.status = SessionStatus::Connecting;
                session.updated_at = crate::model::unix_time();
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
            // Do not mark a resumed job Working before the runtime answers.
            if required {
                self.ensure_agent_runtime(session_id, &events)?;
            }
            // Like a fresh assignment, all prompts waiting for admission
            // belong to one wake, rather than one provider turn per item.
            let prompt = std::iter::once(ticket.prompt.clone())
                .chain(ticket.pending_prompts.iter().cloned())
                .filter(|prompt| !prompt.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if !prompt.is_empty() {
                self.queue_agent_prompt(session_id, prompt, Some(employee.supervisor_id), &events)?;
            }
            return Ok(true);
        }
        let (project_id, project_path) = match self.chain_employee_project(employee)? {
            Some(bound) => bound,
            None => {
                let project = dunce::canonicalize(Path::new(&ticket.project))
                    .with_context(|| format!("project path {} does not exist", ticket.project))?;
                self.register_agent_project(&project, &project)?
            }
        };
        let (workspace, adopted_from) = match ticket.workspace.unwrap_or_default() {
            AgentWorkspace::Local => (SessionWorkspace::Local, None),
            AgentWorkspace::Worktree => {
                let mut base_branch = ticket.base_branch.clone();
                let mut revision = None;
                if required {
                    let (base, sha) = crate::worktree::employee_base(
                        &project_path,
                        base_branch.as_deref(),
                    )
                    .context(
                        "Base revision unavailable. Select an existing Git branch or revision",
                    )?;
                    base_branch = Some(base);
                    revision = Some(sha);
                    self.boss.update_employee_ticket(session_id, |current| {
                        current.base_branch = base_branch.clone()
                    })?;
                }
                let created = crate::worktree::create(
                    &project_path,
                    None,
                    revision.as_deref().or(base_branch.as_deref()),
                    false,
                    &[],
                ).context("Cannot allocate a managed worktree. Check the project and available disk space")?;
                if let Some(sha) = revision {
                    anyhow::ensure!(
                        crate::worktree::verify_employee_checkout(
                            &project_path,
                            &created.path,
                            &created.name
                        )
                        .is_ok_and(|head| head == sha),
                        "Managed worktree does not match its base. Allocate a new worktree"
                    );
                }
                (
                    SessionWorkspace::Worktree {
                        path: created.path,
                        name: created.name,
                        branch: None,
                        base_branch,
                        adopted_by: None,
                        borrowed: false,
                    },
                    None,
                )
            }
            AgentWorkspace::Existing => {
                let target = ticket
                    .adopt_worktree
                    .as_deref()
                    .context("Existing workspaces require an existing worktree path")?;
                let (path, name) = crate::worktree::borrowed_checkout(&project_path, target)?;
                (
                    SessionWorkspace::Worktree {
                        path,
                        name,
                        branch: None,
                        base_branch: None,
                        adopted_by: None,
                        borrowed: true,
                    },
                    None,
                )
            }
            AgentWorkspace::Adopt => {
                let adopt = ticket
                    .adopt_worktree
                    .as_deref()
                    .ok_or_else(|| anyhow!("adopt workspaces require an adoptWorktree path"))?;
                let adoption =
                    self.resolve_worktree_adoption(&project_path, adopt, Some(session_id))?;
                (adoption.workspace, Some(adoption.owner_name))
            }
        };
        let mut envelope = std::iter::once(ticket.prompt.clone())
            .chain(ticket.pending_prompts.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n\n");
        if let Some(owner) = &adopted_from {
            envelope = format!(
                "{envelope}\n\nThis workspace was adopted from {owner}, a finished employee — its \
                 uncommitted work is still in the checkout. Continue it; do not reset or clean \
                 anything you did not make."
            );
        }
        let prompt = envelope;
        let turn_id = Uuid::new_v4();
        let message_id = Uuid::new_v4();
        {
            let mut state = self.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            self.task_store.hydrate(session)?;
            session.project_id = project_id;
            if required {
                session.runtime_mode = employee.verified_runtime_mode();
            }
            session.provider = ticket.provider;
            session.model = Some(ticket.model.clone());
            session.reasoning_effort = ticket.reasoning_effort.clone();
            session.workspace = workspace;
            session.adopt_submitted_prompt(
                &prompt,
                turn_id,
                message_id,
                Some(employee.supervisor_id),
                false,
                None,
            );
            session.updated_at = crate::model::unix_time();
            state.mark_session_dirty(session_id);
            self.task_store.save(&mut state)?;
        }
        self.launch_prepared_session(
            session_id,
            turn_id,
            message_id,
            prompt,
            Some(employee.supervisor_id),
            &events,
        )?;
        Ok(false)
    }

    /// Resolve a `workspace: "adopt"` target. The path must be a
    /// registered worktree of `project`'s repository and owned by a daemon
    /// session whose employee ticket is finished — finished, failed,
    /// cancelled, and retired records all read `expired` here. A live
    /// owner rejects naming the employee holding it. `adopter`, when set,
    /// completes the hand-off: the old session stops claiming the path so
    /// a second adoption cannot share the checkout, and its own revival
    /// is refused rather than resumed into somebody else's worktree.
    pub(super) fn resolve_worktree_adoption(
        &self,
        project: &Path,
        adopt: &Path,
        adopter: Option<Uuid>,
    ) -> anyhow::Result<WorktreeAdoption> {
        use waku_protocol::boss::EmployeeLifecycle;
        let project = dunce::canonicalize(project)
            .with_context(|| format!("project path {} does not exist", project.display()))?;
        let adopt = dunce::canonicalize(adopt)
            .with_context(|| format!("worktree path {} does not exist", adopt.display()))?;
        if !crate::worktree::is_worktree_of(&project, &adopt) {
            bail!(
                "{} is not a registered worktree of {}",
                adopt.display(),
                project.display()
            );
        }
        let claims = |session: &AgentSession| {
            matches!(
                &session.workspace,
                SessionWorkspace::Worktree { path, adopted_by, borrowed: false, .. }
                    if adopted_by.is_none()
                        && dunce::canonicalize(path).is_ok_and(|path| path == adopt)
            )
        };
        let mut state = self.task_state.lock();
        // The hand-off's first write is the `adopted_by` mark, its second
        // the adopter's own binding — a dispatch retried between them finds
        // the mark already crediting this adopter and finishes the move.
        let index = state.sessions.iter().position(&claims).or_else(|| {
            adopter.and_then(|adopter| {
                state.sessions.iter().position(|session| {
                    matches!(
                        &session.workspace,
                        SessionWorkspace::Worktree { path, adopted_by, borrowed: false, .. }
                            if *adopted_by == Some(adopter)
                                && dunce::canonicalize(path).is_ok_and(|path| path == adopt)
                    )
                })
            })
        });
        let Some(index) = index else {
            if state.sessions.iter().any(|session| {
                matches!(
                    &session.workspace,
                    SessionWorkspace::Worktree { path, .. }
                        if dunce::canonicalize(path).is_ok_and(|path| path == adopt)
                )
            }) {
                bail!(
                    "{} was already adopted by another employee",
                    adopt.display()
                );
            }
            bail!(
                "{} is not a daemon-managed employee worktree",
                adopt.display()
            );
        };
        let owner_id = state.sessions[index].id;
        let mut workspace = state.sessions[index].workspace.clone();
        if let SessionWorkspace::Worktree { adopted_by, .. } = &mut workspace {
            *adopted_by = None;
        }
        let employee = self
            .boss
            .employee_including_retired(owner_id)
            .ok_or_else(|| anyhow!("{} is not owned by a summon ticket", adopt.display()))?;
        if employee.lifecycle() != EmployeeLifecycle::Expired {
            bail!(
                "{} is still owned by employee {} — its ticket is {}",
                adopt.display(),
                employee.identity.name,
                format!("{:?}", employee.lifecycle()).to_lowercase()
            );
        }
        if let Some(adopter) = adopter {
            self.verify_retry_repair_adoption(&state, &adopt, owner_id, adopter)?;
        }
        if let Some(adopter) = adopter
            && let SessionWorkspace::Worktree { adopted_by, .. } =
                &mut state.sessions[index].workspace
            && adopted_by.is_none()
        {
            *adopted_by = Some(adopter);
            state.sessions[index].updated_at = crate::model::unix_time();
            state.mark_session_dirty(owner_id);
            self.task_store.save(&mut state)?;
        }
        Ok(WorktreeAdoption {
            owner_name: employee.identity.name,
            workspace,
        })
    }

    /// Retire started notices persisted by older daemons without prompting
    /// the supervisor. Successful dispatch is silent; failures still report
    /// through the employee's normal finish path.
    pub(super) fn retire_dispatch_notifications(&self) {
        for note in self.boss.outbox_pending() {
            let _ = self.boss.outbox_mark_delivered(note.id);
        }
    }

    /// Deliver durable wave-resolution notices to their supervisors. Parked
    /// and delivered messages dedupe on the derived message id, so a restart
    /// re-drives undelivered entries without ever repeating one.
    pub(super) fn deliver_wave_notifications(&self) {
        let pending = self.boss.wave_outbox_pending();
        if pending.is_empty() {
            return;
        }
        let events = self.event_source.lock().clone();
        for note in pending {
            let Some(target) = self.boss.report_target_for(note.supervisor_id) else {
                continue;
            };
            let queued_id = Uuid::from_u128(0xFEED_FACE_u128 << 96 | u128::from(note.id));
            if self.message_landed(target, queued_id) {
                let _ = self.boss.wave_outbox_mark_delivered(note.id);
                continue;
            }
            let total = note.finished + note.failed + note.cancelled;
            let prompt = if note.cancelled == total {
                format!(
                    "Wave \"{}\" resolved — all {total} members were cancelled.",
                    note.wave_id
                )
            } else {
                let mut parts = vec![
                    format!("{} finished", note.finished),
                    format!("{} blocked/failed", note.failed),
                ];
                if note.cancelled > 0 {
                    parts.push(format!("{} cancelled", note.cancelled));
                }
                format!("Wave \"{}\" resolved — {}.", note.wave_id, parts.join(", "))
            };
            if self
                .queue_agent_prompt_with_id(
                    target,
                    prompt,
                    None,
                    true,
                    Some(queued_id),
                    None,
                    &events,
                )
                .is_ok()
            {
                let _ = self.boss.wave_outbox_mark_delivered(note.id);
            }
        }
    }

    fn record_queued_plan_failure(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        error: waku_protocol::boss::PlanContractError,
    ) -> anyhow::Result<()> {
        use waku_protocol::boss::{PlanReadiness, PlanReadinessPhase};
        let Some(binding) = employee.plan_binding.clone() else {
            return Ok(());
        };
        let attempt = employee
            .plan_readiness
            .as_ref()
            .filter(|r| r.phase == PlanReadinessPhase::Blocked)
            .map(|r| r.attempt)
            .unwrap_or_else(Uuid::new_v4);
        self.boss.record_plan_readiness(
            employee.session_id,
            PlanReadiness {
                binding,
                attempt,
                runtime_generation: attempt,
                phase: PlanReadinessPhase::Blocked,
                delivered: false,
                acknowledged: false,
                failure: Some(error),
            },
            true,
        )
    }

    /// Replay trusted controller notices independently of employee CLI credentials.
    /// The notice id is also the durable supervisor message id.
    pub(super) fn deliver_plan_blocker_notifications(&self) {
        let document = self.boss.document();
        let events = self.event_source.lock().clone();
        for employee in document
            .employees
            .iter()
            .chain(document.retired_employees.iter())
        {
            if !employee
                .plan_blockers
                .iter()
                .any(|notice| notice.supervisor_notified_at.is_none())
            {
                continue;
            }
            // A chain-bound employee's plan blocker stays quiet — the
            // attempt's terminal disposition carries it as one incident.
            // Reuse this pass's snapshot: cloning the full Boss document
            // for every retired employee made idle reconciliation expensive.
            if chain_exec::chain_binding_in(&document, employee.session_id).is_some() {
                continue;
            }
            for notice in employee
                .plan_blockers
                .iter()
                .filter(|n| n.supervisor_notified_at.is_none())
            {
                let Some(target) = self.boss.report_target(&employee) else {
                    continue;
                };
                let already = self.message_landed(target, notice.id);
                if already {
                    let _ = self
                        .boss
                        .plan_blocker_notified(employee.session_id, notice.id);
                    continue;
                }
                let prompt = format!(
                    "Required-plan blocker {} recorded for employee {} ({}), attempt {}, runtime {}, plan {}, approved revision {:?}: {}. This notice belongs to that attempt; it does not change a replacement attempt's readiness.",
                    notice.id,
                    employee.identity.name,
                    employee.session_id,
                    notice.attempt,
                    notice.runtime_generation,
                    notice.binding.plan_id,
                    notice.binding.revision_id,
                    notice.error.detail
                );
                let trigger = crate::model::ReportTrigger::new(
                    employee,
                    crate::model::ReportTriggerKind::Blocker,
                );
                // A failed durable mirror may have left an in-memory enqueue.
                // Only retry after removing that same id; persisted messages
                // were already detected above.
                self.agent.remove_queued(target, notice.id);
                if self
                    .queue_agent_prompt_with_id(
                        target,
                        prompt,
                        Some(employee.session_id),
                        true,
                        Some(notice.id),
                        Some(trigger),
                        &events,
                    )
                    .is_ok()
                {
                    let _ = self
                        .boss
                        .plan_blocker_notified(employee.session_id, notice.id);
                }
            }
        }
    }

    /// Restart reconciliation for one interrupted employee. Queued records
    /// never reach here. `dispatching` consults the persisted turn
    /// identity: a session whose first prompt already adopted finishes as
    /// interrupted like any working employee, while an unstarted launch
    /// reverts to the queue — replaying it would double-dispatch, and
    /// reporting it would mourn a job that never ran.
    pub(crate) fn recover_boss_employee(&self, session_id: Uuid) -> anyhow::Result<()> {
        let _admission = self.idle_shutdown.enter()?;
        use waku_protocol::boss::EmployeeLifecycle;
        let Some(entry) = self.boss.employee(session_id) else {
            return Ok(());
        };
        match entry.lifecycle() {
            EmployeeLifecycle::Dispatching => {
                let started = self
                    .task_state
                    .lock()
                    .sessions
                    .iter()
                    .find(|session| session.id == entry.session_id)
                    .is_some_and(|session| session.has_started());
                if started {
                    self.finish_boss_employee(
                        entry.session_id,
                        false,
                        waku_protocol::boss::EmployeeSettle::Restarted,
                    )
                } else {
                    self.boss.revert_dispatch(entry.session_id)?;
                    self.wake_summon_queue();
                    Ok(())
                }
            }
            EmployeeLifecycle::Finishing => self.finish_boss_employee_tail(
                session_id,
                &entry,
                waku_protocol::boss::EmployeeSettle::Restarted,
            ),
            _ => self.finish_boss_employee(
                entry.session_id,
                false,
                waku_protocol::boss::EmployeeSettle::Restarted,
            ),
        }
    }

    /// `summon`: validate and resolve everything before accepting —
    /// caller, persona, grants, prompt, project, resource shape, and a
    /// concrete provider+model — then persist the one admission ticket:
    /// employee record, task shell, and queue sequence. Capacity is a
    /// wait reason, never an admission rejection. Returns the employee id
    /// and whether it was newly admitted; the caller confirms its status
    /// outside the operation lock while the scheduler launches asynchronously.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn summon_employee(
        &self,
        caller: Option<Uuid>,
        persona_id: Option<Uuid>,
        job_title: String,
        prompt: String,
        project: String,
        provider: Option<ProviderKind>,
        model: Option<String>,
        reasoning_effort: Option<String>,
        service_tier: Option<String>,
        workspace: Option<AgentWorkspace>,
        base_branch: Option<String>,
        adopt_worktree: Option<PathBuf>,
        permissions: Option<waku_protocol::boss::PermissionOverrides>,
        boss_authority: bool,
        work_goal: waku_protocol::boss::EmployeeGoal,
        icon: Option<waku_protocol::custom_commands::CustomCommandIcon>,
        resources: Option<waku_protocol::resources::ResourceSet>,
        allow_burst: bool,
        group_id: Option<String>,
        priority: Option<i64>,
        outcome_id: Option<Uuid>,
        new_outcome: Option<waku_protocol::boss::NewOutcome>,
        after_success: Option<String>,
        finishes_outcome: bool,
        prerequisites: Vec<Uuid>,
        plan: Option<String>,
        item: Option<Uuid>,
        assignment_kind: Option<waku_protocol::boss::PlanAssignmentKind>,
        purpose: Option<waku_protocol::boss::EmployeePurpose>,
        request_id: Option<Uuid>,
        needs_attention: bool,
        delivery: Option<waku_protocol::boss::AssistantDelivery>,
        events: &EventSink,
    ) -> anyhow::Result<(Uuid, bool)> {
        use waku_protocol::boss::{AssistantDelivery, EmployeeGoal, EmployeePurpose, PlanAssignmentKind};

        let supervisor = caller
            .or(self.boss.document().session_id)
            .ok_or_else(|| anyhow!("open the boss before summoning employees"))?;
        if prompt.trim().is_empty() {
            bail!("agent sessions require a prompt");
        }
        let assistant = work_goal == EmployeeGoal::Assistant;
        let internal_research = assistant && delivery == Some(AssistantDelivery::Internal);
        let actor_delivery = if assistant { None } else { delivery };
        anyhow::ensure!(!assistant || delivery != Some(AssistantDelivery::ReportOnly),
            "reportOnly delivery is only supported for Actors");
        anyhow::ensure!(actor_delivery != Some(AssistantDelivery::Answer),
            "answer delivery is only supported for Assistants");
        anyhow::ensure!(delivery != Some(AssistantDelivery::Internal) || !needs_attention,
            "internal delivery conflicts with --needs-attention");
        if assistant {
            anyhow::ensure!(
                self.boss.is_boss(supervisor) || self.boss.is_chat_coordinator(supervisor),
                "only Boss can summon an Assistant"
            );
            anyhow::ensure!(
                outcome_id.is_none()
                    && new_outcome.is_none()
                    && plan.is_none()
                    && item.is_none()
                    && group_id.is_none(),
                "an Assistant cannot join an outcome, plan, or wave"
            );
            anyhow::ensure!(
                !boss_authority && workspace != Some(AgentWorkspace::Adopt),
                "an Assistant cannot adopt a worktree or have Boss authority"
            );
        }
        let existing = workspace == Some(AgentWorkspace::Existing);
        anyhow::ensure!(
            !existing || assistant,
            "Only an Assistant may borrow an existing worktree"
        );
        anyhow::ensure!(
            !existing || base_branch.is_none(),
            "An existing worktree does not take a base branch"
        );
        // Adoption validates at admission — the summoner hears a bad path
        // or a live owner immediately — and again at dispatch, since a
        // queued ticket's target can be claimed or revived meanwhile.
        let mut adopt_worktree = match (workspace, adopt_worktree) {
            (Some(AgentWorkspace::Existing | AgentWorkspace::Adopt), Some(path)) => Some(path),
            (Some(AgentWorkspace::Existing), None) => {
                bail!("Existing workspaces require an existing worktree path")
            }
            (Some(AgentWorkspace::Adopt), None) => {
                bail!("adopt workspaces require an adoptWorktree path")
            }
            (_, Some(_)) => bail!("adoptWorktree requires workspace \"adopt\" or \"existing\""),
            _ => None,
        };
        let purpose = if assistant {
            Some(EmployeePurpose::Helping)
        } else {
            purpose
        };
        let assignment_kind = if assistant {
            Some(PlanAssignmentKind::Research)
        } else {
            assignment_kind
        };
        let explicit_purpose = purpose;
        let resolved_purpose =
            self.boss
                .document()
                .employee_purpose(purpose, persona_id, assignment_kind);
        // Fingerprint caller intent, independent of editable persona defaults.
        let purpose = purpose.or_else(|| {
            assignment_kind.map(waku_protocol::boss::EmployeePurpose::from_assignment_kind)
        });
        let assignment_kind = assignment_kind.unwrap_or_default();
        let mut fingerprint_fields = serde_json::json!({
            "personaId": persona_id, "jobTitle": job_title, "prompt": prompt,
            "project": project, "provider": provider, "model": model,
            "reasoningEffort": reasoning_effort, "workspace": workspace,
            "baseBranch": base_branch, "adoptWorktree": adopt_worktree,
            "permissions": permissions, "bossAuthority": boss_authority,
            "workGoal": work_goal, "icon": icon, "resources": resources,
            "allowBurst": allow_burst, "groupId": group_id,
            "priority": priority, "outcomeId": outcome_id, "newOutcome": new_outcome,
            "afterSuccess": after_success, "finishesOutcome": finishes_outcome,
            "prerequisites": prerequisites,
            "plan": plan, "item": item, "assignmentKind": assignment_kind,
            "needsAttention": needs_attention,
        });
        if let Some(tier) = &service_tier {
            fingerprint_fields["serviceTier"] = serde_json::json!(tier);
        }
        if let Some(delivery) = actor_delivery {
            fingerprint_fields["delivery"] = serde_json::to_value(delivery)?;
        }
        let legacy_fingerprint = serde_json::to_string(&fingerprint_fields)?;
        if let Some(purpose) = purpose {
            fingerprint_fields["purpose"] = serde_json::to_value(purpose)?;
        }
        let fingerprint = serde_json::to_string(&fingerprint_fields)?;
        let fingerprint = if internal_research {
            format!("internal:{fingerprint}")
        } else {
            fingerprint
        };
        if let Some(request_id) = request_id {
            let document = self.boss.document();
            if let Some(existing) = document
                .employees
                .iter()
                .chain(document.retired_employees.iter())
                .find(|entry| entry.request_id == Some(request_id))
            {
                if existing.request_fingerprint.as_deref() == Some(fingerprint.as_str())
                    || (explicit_purpose.is_none()
                        && existing.request_fingerprint.as_deref()
                            == Some(legacy_fingerprint.as_str()))
                {
                    // Lost-response retry — the original admission stands,
                    // including after its roster record has retired.
                    return Ok((existing.session_id, false));
                }
                bail!("requestId was already used for a different summon");
            }
        }
        let project = dunce::canonicalize(&project)?
            .into_os_string()
            .into_string()
            .map_err(|_| anyhow!("Invalid project path"))?;
        let mut local_write_approved = None;
        let workspace = if existing {
            workspace
        } else if assistant {
            Some(AgentWorkspace::Local)
        } else if !self.verify_employee_launches() {
            workspace
        } else if work_goal == EmployeeGoal::Actor
            && matches!(workspace, None | Some(AgentWorkspace::Local))
            && employee_admission::outside_git(Path::new(&project))
        {
            local_write_approved = Some(false);
            Some(AgentWorkspace::Local)
        } else {
            anyhow::ensure!(
                workspace != Some(AgentWorkspace::Local),
                "Local checkout blocked. Request a managed worktree. No employee started"
            );
            Some(workspace.unwrap_or(AgentWorkspace::Worktree))
        };
        let purpose = resolved_purpose.ok_or_else(|| anyhow!(
            "summon requires purpose (building or helping) or a persona default or explicit assignmentKind (implementation or research)"
        ))?;
        // The plan tag resolves at admission — unknown or closed plans and
        // unknown or finished items fail here rather than landing untagged.
        let plan_binding =
            self.boss
                .effective_plan_binding(plan.as_deref(), outcome_id, item, assignment_kind)?;
        if let Some(adopt) = &adopt_worktree {
            if existing {
                crate::worktree::borrowed_checkout(Path::new(&project), adopt)?;
                adopt_worktree = Some(
                    dunce::canonicalize(adopt).context("Existing worktree path is unavailable")?,
                );
            } else {
                self.resolve_worktree_adoption(Path::new(&project), adopt, None)?;
            }
        }
        let permissions = if assistant {
            Some(waku_protocol::boss::PermissionOverrides {
                bucket_ids: Some(Vec::new()),
                integration_ids: Some(Vec::new()),
                summon_employees: Some(false),
                computer_use: Some(false),
            })
        } else {
            permissions
        };
        let mut employee = self.boss.prepare_employee(
            supervisor,
            persona_id,
            job_title.clone(),
            permissions,
            boss_authority,
            work_goal,
            icon,
        )?;
        let selection = AgentCreateSelection {
            provider,
            model,
            title: Some(employee.identity.name.clone()),
            reasoning_effort,
            service_tier: service_tier.clone(),
            context_window: None,
        };
        let resolved = self.resolve_agent_task_selection(
            Some(supervisor),
            &selection,
            Path::new(&project),
            &prompt,
            true,
        )?;
        if assistant {
            anyhow::ensure!(
                resolved.provider == ProviderKind::Codex && !resolved.sender_environment.is_cloud(),
                "Assistants require a local Codex runtime. Select local Codex and retry"
            );
        }
        // A ticket counts a concrete provider+model pair — never an
        // ambiguous `default` bucket. When neither the request nor the
        // catalog names one, the summoner must say so explicitly.
        let model_id = resolved
            .model
            .clone()
            .or_else(|| resolved.concrete_model.clone())
            .ok_or_else(|| {
                anyhow!("could not resolve a concrete model — pass `model` explicitly")
            })?;
        let resources = resources.unwrap_or_default();
        if !resource_set_empty(&resources) {
            self.resource_broker()?.validate_set(&resources)?;
        }
        let chat_prompt = if assistant || self.boss.is_boss(supervisor) || self.boss.is_chat_coordinator(supervisor) {
            let mut state = self.task_state.lock();
            let supervisor = state
                .session_mut(supervisor)
                .context("Boss session is missing")?;
            self.task_store.hydrate(supervisor)?;
            supervisor.active_turn_id().and_then(|turn| {
                supervisor
                    .messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message.turn_id == Some(turn)
                            && message.role == crate::model::MessageRole::User
                            && ((!message.hidden && message.sent_by_task.is_none())
                                || self.boss.chat_recovery_origin(supervisor.id, message.id).is_some())
                    })
                    .map(|message| message.id)
            })
        } else {
            None
        };
        let assistant_prompt = if assistant {
            let id = chat_prompt.context("an Assistant needs an originating user prompt; dispatch from an active Boss Chat request")?;
            Some(self.boss.chat_recovery_origin(supervisor, id).unwrap_or(id))
        } else {
            None
        };
        if internal_research {
            let document = self.boss.document();
            anyhow::ensure!(document.chat_requests.iter().any(|request| {
                request.coordinator_session == Some(supervisor)
                    && matches!(request.status, waku_protocol::boss_chat::RequestStatus::Active
                        | waku_protocol::boss_chat::RequestStatus::Blocked)
                    && document.chat_prompts.iter().any(|prompt| {
                        Some(prompt.id) == assistant_prompt
                            && prompt.routing.request_id() == Some(request.id)
                    })
            }), "internal delivery requires an active Boss Chat request; dispatch from that request");
        }
        let mut workspace = workspace;
        let mut base_branch = if assistant { None } else { base_branch };
        if assistant
            && !existing
            && base_branch.is_none()
            && self.boss.document().chat_requests.iter().any(|request| {
                request.coordinator_session == Some(supervisor) && request.project_id.is_none()
            })
        {
            let owned = dunce::canonicalize(self.boss.owned_workspace()?)?;
            if dunce::canonicalize(&project).is_ok_and(|requested| owned == requested) {
                workspace = Some(AgentWorkspace::Worktree);
                base_branch = Some(ensure_projectless_assistant_base(&owned)?);
            }
        }
        let ticket = waku_protocol::boss::SummonTicket {
            local_write_approved,
            checks: Vec::new(),
            sequence: 0,
            generation: 1,
            provider: resolved.provider,
            model: model_id,
            reasoning_effort: resolved.reasoning_effort.clone(),
            service_tier,
            prompt: if internal_research {
                format!("Report the requested evidence, sources, and limitations to Boss in your final response. Boss owns the request update.\n\n{prompt}")
            } else {
                prompt.clone()
            },
            project: project.clone(),
            workspace,
            base_branch,
            adopt_worktree,
            resources,
            allow_burst,
            human_interaction: false,
            force_start: false,
            composer_receipts: Vec::new(),
            assistant_prompt,
            internal_research,
            full_access: self.employee_inherits_full_access(supervisor, resolved.sender_mode),
            pending_prompts: Vec::new(),
            transferred_prompt_ids: Vec::new(),
            group_id,
            priority,
            outcome_id,
            reservation: None,
            pending_resources: None,
            pending_reservation: None,
            blocked_by: Vec::new(),
            dispatch_event: None,
            interruptions: Vec::new(),
            resume_count: 0,
            last_resumed_cause: None,
        };
        employee.request_id = request_id;
        employee.request_fingerprint = request_id.map(|_| fingerprint);
        employee.needs_attention = needs_attention;
        employee.assignment_kind = assignment_kind;
        employee.purpose = Some(purpose);
        employee.plan_id = plan_binding.as_ref().map(|binding| binding.plan_id);
        employee.item_id = item;
        employee.plan_binding = plan_binding;
        let session = self.employee_session_shell(&employee, &resolved, &ticket)?;
        let chat_project = if (chat_prompt.is_some() || self.boss.is_chat_coordinator(supervisor))
            && !crate::projectless::is_projectless_path(Path::new(&ticket.project))
            && dunce::canonicalize(self.boss.owned_workspace()?)? != Path::new(&ticket.project)
        {
            Some(session.project_id)
        } else {
            None
        };
        let employee = if self.boss.uses_database() {
            let session_id = employee.session_id;
            let employee = {
                let mut state = self.task_state.lock();
                state.push_session(session);
                let batch = self.task_store.save_batch(&mut state);
                let mut host = self.task_store.session_commit(&batch);
                match self.boss.enqueue_assignment_with(
                    employee,
                    ticket,
                    new_outcome,
                    finishes_outcome,
                    after_success,
                    prerequisites,
                    actor_delivery,
                    chat_prompt,
                    chat_project,
                    Some(&mut host),
                ) {
                    Ok(employee) => {
                        state.unmark_sessions_dirty(&batch.dirty_ids);
                        employee
                    }
                    Err(error) => {
                        state.sessions.retain(|session| session.id != session_id);
                        state.unmark_sessions_dirty(&std::collections::HashSet::from([session_id]));
                        return Err(error);
                    }
                }
            };
            self.boss.notify_session_commit();
            employee
        } else {
            {
                let mut state = self.task_state.lock();
                state.push_session(session);
                self.task_store.save(&mut state)?;
            }
            let session_id = employee.session_id;
            // Outcome validation and publication share the employee's admission
            // transaction, including a new parent and its finishing designation.
            let employee = match self.boss.enqueue_assignment_with(
                employee,
                ticket,
                new_outcome,
                finishes_outcome,
                after_success,
                prerequisites,
                actor_delivery,
                chat_prompt,
                chat_project,
                None,
            ) {
                Ok(employee) => employee,
                Err(error) => {
                    self.remove_session_shell(session_id);
                    return Err(error);
                }
            };
            employee
        };
        let session_id = employee.session_id;
        self.post_summon_marker(supervisor, &employee, events)?;
        self.wake_summon_queue();
        Ok((session_id, true))
    }

    pub(super) fn employee_inherits_full_access(
        &self,
        supervisor: Uuid,
        mode: crate::model::RuntimeMode,
    ) -> bool {
        mode == crate::model::RuntimeMode::FullAccess && self.boss.has_boss_authority(supervisor)
    }

    /// The durable summon card in the supervisor's transcript — name, seed,
    /// title, and icon frozen at admission so the row still renders after
    /// the roster record retires — plus the live-stream send a registered
    /// runtime can take. The marker is quiet: it reports admission happened,
    /// never a supervisor prompt.
    pub(super) fn post_summon_marker(
        &self,
        supervisor: Uuid,
        employee: &waku_protocol::boss::BossEmployee,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        let summon_card = {
            let document = self.boss.document();
            waku_protocol::model::BossSummonCard {
                session_id: employee.session_id,
                work_goal: employee.work_goal,
                name: employee.identity.name.clone(),
                avatar_seed: employee.identity.avatar_seed.clone(),
                avatar_style: employee.identity.avatar_style,
                job_title: employee.job_title.clone(),
                icon: employee
                    .icon
                    .filter(|icon| icon.is_employee_icon())
                    .or_else(|| {
                        document
                            .personas
                            .iter()
                            .find(|persona| persona.id == employee.persona_id)
                            .and_then(|persona| persona.icon)
                            .filter(|icon| icon.is_employee_icon())
                    }),
            }
        };
        // The summon marker lands in the supervisor's transcript now —
        // the card reads the roster for live status and shows its queued
        // state until the ticket dispatches.
        let mut marker = crate::model::ActivityItem::new(
            None,
            crate::model::ActivityKind::Tool,
            format!(
                "Summoned {} — {}",
                employee.identity.name, employee.job_title
            ),
            None,
            true,
        )
        .with_tool_name(Some(waku_protocol::model::BOSS_SUMMON_TOOL_NAME));
        marker.arguments = Some(serde_json::to_string(&summon_card)?);
        let event = DriverEvent::RichActivity(marker);
        record_boss_event(&self.task_state, &self.task_store, supervisor, &event)?;
        // `Command::Boss` requests carry no runtime id — the agent CLI
        // sends nil — so the card must ride the supervisor's registered
        // runtime or the hub's runtime check drops it. A supervisor with
        // no live runtime (an idle boss) gets the persisted marker only:
        // there is no stream to light up.
        if let Some(runtime_id) = self
            .sessions
            .lock()
            .get(&supervisor)
            .map(|entry| entry.runtime_id)
        {
            let _ = events
                .for_session(supervisor, runtime_id)
                .send(event_to_wire(event)?);
        }
        Ok(())
    }

    /// Wait for a persisted admission denial or a completed dispatch, outside
    /// the operation lock so the scheduler and cancellation can make progress.
    pub(super) fn confirm_summoned_result(
        &self,
        session_id: Uuid,
        newly_admitted: bool,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{BossResult, EmployeeLifecycle};
        let timeout = if self.verify_employee_launches() {
            20
        } else {
            2
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
        let result = loop {
            let result = self.summoned_result(session_id)?;
            let confirmed = match &result {
                BossResult::Summoned {
                    state: EmployeeLifecycle::Queued,
                    admission,
                    ..
                } => admission
                    .as_ref()
                    .is_some_and(|admission| !admission.blocked_by.is_empty()),
                BossResult::Summoned {
                    state: EmployeeLifecycle::Dispatching,
                    ..
                } => false,
                _ => true,
            };
            if confirmed {
                break result;
            }
            if std::time::Instant::now() >= deadline {
                bail!(
                    "summon accepted as {session_id}, but admission is not yet confirmed; inspect this employee or retry with the same requestId; do not summon a duplicate"
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        // A new launch that failed inside the wait surfaces as the summon
        // error it used to be — the ticket is expired either way, and a
        // supervisor that scripted on failure sees it immediately rather
        // than in the finish report.
        if newly_admitted
            && !matches!(&result,BossResult::Summoned{admission:Some(a),..} if a.checks.last().is_some_and(|c|c.blocked.is_some()))
            && let waku_protocol::boss::BossResult::Summoned {
                state: waku_protocol::boss::EmployeeLifecycle::Expired,
                ..
            } = result
            && let Some(error) = self
                .boss
                .employee(session_id)
                .and_then(|employee| employee.blocker)
                .filter(|note| note.starts_with("Employee launch failed"))
        {
            bail!("{error}");
        }
        Ok(result)
    }

    /// The `Summoned` payload for the employee's current state —
    /// `queued` carries position and wait reasons; dispatched states
    /// carry the resolved selection. A retired record resolves too, so
    /// state-resolving ops can report an expired employee truthfully.
    pub(super) fn summoned_result(
        &self,
        session_id: Uuid,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{BossResult, SummonAdmission};
        let employee = self
            .boss
            .employee_with_queue_position(session_id)
            .or_else(|| {
                self.boss
                    .employee_including_retired(session_id)
                    .map(|employee| (employee, None))
            })
            .ok_or_else(|| anyhow!("employee record is missing"))?;
        let (employee, queue_position) = employee;
        Ok(BossResult::Summoned {
            session_id,
            state: employee.lifecycle(),
            admission: employee.ticket.as_ref().map(|ticket| SummonAdmission {
                workspace: ticket.workspace,
                checks: ticket.checks.clone(),
                provider: ticket.provider,
                model: ticket.model.clone(),
                reasoning_effort: ticket.reasoning_effort.clone(),
                queue_position,
                blocked_by: ticket.blocked_by.clone(),
                force_start: ticket.force_start,
            }),
        })
    }

    /// Reconstruct a memory-only shell from its committed admission identity;
    /// this creates neither a turn nor a provider session.
    fn restore_employee_shell(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        ticket: &waku_protocol::boss::SummonTicket,
    ) -> anyhow::Result<()> {
        let project_root = self
            .chain_employee_project(employee)?
            .map(|(_, root)| root)
            .unwrap_or_else(|| PathBuf::from(&ticket.project));
        let resolved = self.resolve_agent_task_selection(
            Some(employee.supervisor_id),
            &AgentCreateSelection {
                provider: Some(ticket.provider),
                model: Some(ticket.model.clone()),
                reasoning_effort: ticket.reasoning_effort.clone(),
                title: Some(employee.identity.name.clone()),
                service_tier: ticket.service_tier.clone(),
                context_window: None,
            },
            &project_root,
            &ticket.prompt,
            true,
        )?;
        self.create_employee_shell(employee, &resolved, ticket)
    }

    /// The minimal managed task a queued ticket owns: registered project,
    /// stamped session, resolved selection — but no adopted prompt,
    /// worktree, runtime, or claims until dispatch.
    pub(super) fn create_employee_shell(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        resolved: &ResolvedAgentSelection,
        ticket: &waku_protocol::boss::SummonTicket,
    ) -> anyhow::Result<()> {
        let session = self.employee_session_shell(employee, resolved, ticket)?;
        let mut state = self.task_state.lock();
        state.push_session(session);
        self.task_store.save(&mut state)?;
        Ok(())
    }

    fn employee_session_shell(
        &self,
        employee: &waku_protocol::boss::BossEmployee,
        resolved: &ResolvedAgentSelection,
        ticket: &waku_protocol::boss::SummonTicket,
    ) -> anyhow::Result<AgentSession> {
        let project_id = match self.chain_employee_project(employee)? {
            Some((id, _)) => id,
            None => {
                let project = dunce::canonicalize(Path::new(&ticket.project))
                    .with_context(|| format!("project path {} does not exist", ticket.project))?;
                self.register_agent_project(&project, &project)?.0
            }
        };
        let mut session = AgentSession::new(project_id, resolved.provider);
        session.id = employee.session_id;
        session.set_title(&employee.identity.name);
        session.agent_rename_allowed = false;
        session.boss_managed = true;
        session.runtime_mode = if ticket.full_access {
            crate::model::RuntimeMode::FullAccess
        } else if self.verify_employee_launches() {
            crate::model::RuntimeMode::Auto
        } else {
            resolved.sender_mode
        };
        session.environment = resolved.sender_environment;
        session.model = Some(ticket.model.clone());
        if let Some(run) = &resolved.routed {
            session.route_decision = Some(run.decision.clone());
        }
        session.reasoning_effort = resolved.reasoning_effort.clone();
        session.service_tier = resolved.service_tier.clone();
        session.context_window = resolved.context_window.clone();
        Ok(session)
    }

    /// Drop a task shell whose admission never committed — best-effort
    /// cleanup so an orphan shell cannot surface as a real employee task.
    pub(super) fn remove_session_shell(&self, session_id: Uuid) {
        let mut state = self.task_state.lock();
        let before = state.sessions.len();
        state.sessions.retain(|session| session.id != session_id);
        if state.sessions.len() != before {
            let _ = self.task_store.save(&mut state);
        }
    }

    /// End a queued ticket that will never dispatch — a supervisor stop,
    /// a stale binding, or a task archived out from under it. `cancelled`
    /// is durable intent — it lands before the transcript row and the
    /// finish so a racing settle classifies as the intentional stop it is.
    pub(super) fn stop_queued_employee(&self, session_id: Uuid) -> anyhow::Result<()> {
        self.boss.mark_cancelled(session_id)?;
        record_daemon_interrupt(
            &self.task_state,
            &self.task_store,
            session_id,
            Some("Cancelled while queued"),
        )?;
        self.finish_boss_employee(
            session_id,
            false,
            waku_protocol::boss::EmployeeSettle::Stopped,
        )
    }

    /// Stop every queued employee in a batch of session ids — the durable
    /// half of a task archive or removal. A queued shell is memory-only,
    /// so a flag on it dies at restart; the roster record's stop is what
    /// recovery consults before reconstructing anything.
    pub(super) fn stop_queued_employees(&self, session_ids: &[Uuid]) {
        for session_id in session_ids {
            if self.boss.employee_lifecycle(*session_id)
                != Some(waku_protocol::boss::EmployeeLifecycle::Queued)
            {
                continue;
            }
            if let Err(error) = self.stop_queued_employee(*session_id) {
                eprintln!("could not stop queued employee {session_id}: {error:#}");
            }
        }
    }

    /// Only the authenticated human UI command reaches this lane. Persist the
    /// prompt and exemption together before dispatch; the lifecycle owner
    /// serializes this transaction with scheduler snapshots and cancellation.
    pub(super) fn employee_composer_prompt(
        &self,
        session_id: Uuid,
        submission_id: Uuid,
        prompt: String,
        delivery: AgentPromptDelivery,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{BossResult, EmployeeComposerReceipt, EmployeeLifecycle};
        anyhow::ensure!(
            self.settings.get().boss_experiment_enabled,
            "Boss is disabled by the experiment setting"
        );
        self.boss.activate()?;
        anyhow::ensure!(
            !prompt.trim().is_empty(),
            "employee prompts cannot be empty"
        );
        let queued = self.boss.with_operation_lock(|| -> anyhow::Result<bool> {
            let lifecycle = self.runtime_lifecycles.session(session_id);
            let _owner = lifecycle.lock();
            self.boss.require_control(None, session_id)?;
            let employee = self
                .boss
                .employee_including_retired(session_id)
                .ok_or_else(|| anyhow!("{session_id} is not a Boss employee"))?;
            let ticket = employee
                .ticket
                .as_ref()
                .ok_or_else(|| anyhow!("employee has no admission ticket"))?;
            if let Some(receipt) = ticket
                .composer_receipts
                .iter()
                .find(|receipt| receipt.submission_id == submission_id)
            {
                anyhow::ensure!(
                    receipt.prompt == prompt && receipt.delivery == delivery,
                    "composer submission id was reused with different content"
                );
                anyhow::ensure!(
                    receipt.accepted,
                    "composer submission delivery is uncertain; it will not be replayed"
                );
                return Ok(false);
            }
            if let Some(reason) = self
                .boss
                .document()
                .employee_prompt_control(session_id)
                .reason
            {
                bail!("{reason}");
            }
            anyhow::ensure!(
                employee.lifecycle() != EmployeeLifecycle::Finishing,
                "employee is finishing; try again once it has settled"
            );
            let mut receipt = EmployeeComposerReceipt {
                submission_id,
                prompt: prompt.clone(),
                delivery,
                accepted: true,
            };
            match employee.lifecycle() {
                EmployeeLifecycle::Queued => {
                    self.boss.update_employee_ticket(session_id, |ticket| {
                        ticket.pending_prompts.push(prompt.clone());
                        ticket.human_interaction = true;
                        ticket.composer_receipts.push(receipt);
                    })?;
                    Ok(true)
                }
                EmployeeLifecycle::Expired => {
                    self.requeue_employee(session_id, None, |ticket, started| {
                        if started {
                            ticket.prompt.clear();
                            ticket.pending_prompts.push(prompt.clone());
                        } else {
                            ticket.prompt = prompt.clone();
                            ticket.pending_prompts.clear();
                        }
                        ticket.human_interaction = true;
                        ticket.composer_receipts.push(receipt);
                    })?;
                    Ok(true)
                }
                _ => {
                    // Preserve live steering/queue delivery. Intent precedes
                    // provider contact: a crash in the forwarding window is
                    // uncertain, never an automatic duplicate provider call.
                    let driver = self.steerable_driver(session_id);
                    if delivery == AgentPromptDelivery::Steer && driver.is_none() {
                        bail!("employee has no steerable running turn");
                    }
                    receipt.accepted = false;
                    self.boss.update_employee_ticket(session_id, |ticket| {
                        ticket.composer_receipts.push(receipt);
                    })?;
                    match (delivery, driver) {
                        (
                            AgentPromptDelivery::Interrupt | AgentPromptDelivery::Steer,
                            Some(driver),
                        ) => {
                            self.send_agent_steer_with_id(
                                &driver,
                                session_id,
                                prompt.clone(),
                                None,
                                Some(submission_id),
                            );
                        }
                        _ => self.queue_agent_prompt_with_id(
                            session_id,
                            prompt.clone(),
                            None,
                            false,
                            Some(submission_id),
                            None,
                            events,
                        )?,
                    }
                    self.boss.update_employee_ticket(session_id, |ticket| {
                        if let Some(receipt) = ticket
                            .composer_receipts
                            .iter_mut()
                            .find(|receipt| receipt.submission_id == submission_id)
                        {
                            receipt.accepted = true;
                        }
                    })?;
                    Ok(false)
                }
            }
        })?;
        if queued {
            // Attempt this employee now, independently of the summon queue's
            // model ordering. The broker still owns resource FIFO.
            if let Some(employee) = self.boss.employee(session_id) {
                self.dispatch_queued_head(&employee)?;
            }
            self.wake_summon_queue();
        }
        Ok(BossResult::Saved)
    }

    /// The human's `startNow` on an employee — commit the durable force
    /// flag under the operation lock, then attempt the ticket through the
    /// one dispatch path: the broker grant and `mark_dispatching`'s
    /// generation CAS stay the single winner, so double-presses and a
    /// racing automatic admission can never launch twice. The launch
    /// runs after the lock so other operations never stall behind a
    /// provider spawn. An employee already past the queue resolves to
    /// its settled lifecycle — the no-op a stale card needs, not an
    /// error — and a still-blocked ticket keeps its truthful wait reason.
    pub(super) fn control_employee_start_now(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::EmployeeLifecycle;
        let queued = self.boss.with_operation_lock(|| -> anyhow::Result<bool> {
            let lifecycle = self.runtime_lifecycles.session(session_id);
            let _owner = lifecycle.lock();
            self.boss.require_control(caller, session_id)?;
            if self.boss.employee_lifecycle(session_id) != Some(EmployeeLifecycle::Queued) {
                return Ok(false);
            }
            // A human press is the explicit continue the memory guard's
            // pause fence exists to wait for — the same acknowledgment a
            // task `Start` or a human `resume` already carries. A boss or
            // supervisor press keeps the fence and reports the wait reason;
            // admission itself never clears it.
            if caller.is_none() {
                self.memory_guard.user_resume(session_id)?;
            }
            self.boss.force_start_employee(session_id)
        })?;
        if queued {
            if let Some(employee) = self.boss.employee(session_id) {
                self.dispatch_queued_head(&employee)?;
            }
            self.wake_summon_queue();
        }
        self.summoned_result(session_id)
    }

    /// Controls a queued employee's ticket. `prompt` appends durable
    /// instructions to the dispatch envelope; `steer` cannot steer a turn
    /// that does not exist; `stop` cancels the pending work; model and
    /// workspace edits rewrite the ticket in place, keeping its sequence.
    pub(super) fn control_queued_employee(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        action: waku_protocol::boss::EmployeeControl,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::{BossResult, EmployeeControl};
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        match action {
            EmployeeControl::SetAccess { .. } => unreachable!("handled before queue dispatch"),
            EmployeeControl::Prompt { prompt, delivery, .. } => {
                if prompt.trim().is_empty() {
                    bail!("employee prompts cannot be empty");
                }
                if matches!(delivery.unwrap_or_default(), AgentPromptDelivery::Steer) {
                    bail!("employee is queued, not running — steer needs a live turn");
                }
                if !self.boss.append_queued_prompt(session_id, prompt)? {
                    bail!("employee is no longer queued");
                }
                Ok(BossResult::Saved)
            }
            EmployeeControl::Steer { .. } => {
                bail!("employee is queued, not running — steer needs a live turn")
            }
            EmployeeControl::Stop => {
                self.stop_queued_employee(session_id)?;
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetModel {
                provider,
                model,
                reasoning_effort,
            } => {
                let (model_id, effort) = self.check_employee_replacement(
                    session_id,
                    provider,
                    &model,
                    reasoning_effort,
                )?;
                if !self.boss.reticket(session_id, |ticket| {
                    ticket.provider = provider;
                    ticket.model = model_id.clone();
                    ticket.reasoning_effort = effort;
                })? {
                    bail!("employee is no longer queued");
                }
                self.wake_summon_queue();
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetResources { resources } => {
                if !resource_set_empty(&resources) {
                    self.resource_broker()?.validate_set(&resources)?;
                }
                if !self.boss.reticket(session_id, |ticket| {
                    ticket.resources = resources.clone();
                })? {
                    bail!("employee is no longer queued");
                }
                // The next scheduler pass re-attempts admission against the
                // edited set — a ticket that now over-declares simply waits.
                self.wake_summon_queue();
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetWorkspace {
                workspace,
                base_branch,
            } => {
                anyhow::ensure!(
                    workspace != AgentWorkspace::Local || !self.verify_employee_launches(),
                    "Employees require a managed Git worktree"
                );
                if matches!(workspace, AgentWorkspace::Adopt | AgentWorkspace::Existing) {
                    bail!(
                        "adopting a worktree is summon-only — setWorkspace accepts \"local\" or \"worktree\""
                    );
                }
                if matches!(workspace, AgentWorkspace::Worktree)
                    && base_branch
                        .as_deref()
                        .is_none_or(|branch| branch.trim().is_empty())
                {
                    bail!("worktree workspaces require a base branch");
                }
                if !self.boss.reticket(session_id, |ticket| {
                    ticket.workspace = Some(workspace);
                    ticket.base_branch = base_branch.clone();
                    ticket.local_write_approved = None;
                    ticket.adopt_worktree = None;
                })? {
                    bail!("employee is no longer queued");
                }
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetPermissions { permissions } => {
                self.boss
                    .set_employee_permissions(caller, session_id, permissions)?;
                self.boss.reset_context(session_id);
                self.agent.mark_memory_undelivered(session_id);
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetPersona { persona_id } => {
                self.boss.set_employee_persona(session_id, persona_id)?;
                self.boss.reset_context(session_id);
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetPurpose { purpose } => {
                self.boss.set_employee_purpose(session_id, purpose)?;
                Ok(BossResult::Saved)
            }
            EmployeeControl::SetPlan { plan, item } => {
                self.boss.set_employee_plan(session_id, plan, item)?;
                Ok(BossResult::Saved)
            }
            EmployeeControl::StartNow | EmployeeControl::ApproveLocalWrites { .. } => {
                unreachable!("startNow resolves ahead of queued-state routing")
            }
        }
    }

    /// `setResources` on a live employee: park the new set on its ticket
    /// under a fresh reservation id and let the scheduler re-admit it in
    /// place. The running turn is never interrupted — a set that cannot
    /// grant yet simply waits on the record while the employee keeps its
    /// current claims.
    pub(super) fn control_employee_resources(
        &self,
        session_id: Uuid,
        resources: waku_protocol::resources::ResourceSet,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        self.boss.require_active(session_id)?;
        if !resource_set_empty(&resources) {
            self.resource_broker()?.validate_set(&resources)?;
        }
        let (base, _started) = self.ticket_base_for(session_id)?;
        let reservation = Uuid::new_v4();
        let replaced =
            self.boss
                .request_resource_update(session_id, base, resources, reservation)?;
        // A superseded parked id may already hold a grant — release it so
        // the ledger never orphans capacity.
        if let Some(stale) = replaced
            && let Ok(broker) = self.resource_broker()
        {
            broker.release_admission(session_id, stale);
        }
        self.wake_summon_queue();
        Ok(waku_protocol::boss::BossResult::Saved)
    }

    /// Verified tickets always re-enter admission, including for effort alone.
    pub(super) fn control_employee_model(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        provider: ProviderKind,
        model: &str,
        reasoning_effort: Option<String>,
        events: &EventSink,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        let was_expired = self.boss.employee(session_id).is_some_and(|e| e.expired())
            || self
                .boss
                .document()
                .retired_employees
                .iter()
                .any(|e| e.session_id == session_id);
        let required = self.verify_employee_launches();
        let (model_id, effort) =
            self.check_employee_replacement(session_id, provider, model, reasoning_effort)?;
        if was_expired {
            // Requeue owns role, chain and adopted-worktree validation.
            // Selection and continuation commit in the same ticket update;
            // waking admission can never launch the previous selection.
            let cause = self
                .boss
                .employee_including_retired(session_id)
                .and_then(|employee| employee.expiry.map(|expiry| expiry.cause))
                .unwrap_or(waku_protocol::boss::ExpiryCause::Finished);
            self.requeue_employee(session_id, caller, |ticket, started| {
                ticket.provider = provider;
                ticket.model = model_id.clone();
                ticket.reasoning_effort = effort.clone();
                if started {
                    ticket.prompt.clear();
                    ticket.pending_prompts.push(format!(
                        "Your supervisor changed your model configuration to {} {model_id}. \
                         Verify the state of your partial work and continue where it left off.",
                        provider.display_name(),
                    ));
                }
                ticket.resume_count = ticket.resume_count.saturating_add(1);
                ticket.last_resumed_cause = Some(cause);
            })?;
            return Ok(waku_protocol::boss::BossResult::Saved);
        }
        let (current, runtime_mode) = {
            let state = self.task_state.lock();
            let session = state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            (
                (session.provider, session.model.clone()),
                session.runtime_mode,
            )
        };
        let interrupted = self.agent.has_open_turn(session_id);
        let model_changed =
            current.0 != provider || current.1.as_deref() != Some(model_id.as_str());
        let continuation = format!(
            "You were interrupted — your supervisor changed your model configuration to {} \
             {model_id}{}. Verify the state of your partial work and continue where it left off.",
            provider.display_name(),
            effort
                .as_deref()
                .map(|effort| format!(" at {effort} effort"))
                .unwrap_or_default(),
        );
        if !required && !model_changed {
            let runtime = self
                .sessions
                .lock()
                .get(&session_id)
                .map(|entry| entry.driver.clone());
            // Options ride on every `turn/start`, so a driver that takes
            // them retunes the next invocation; a refusal while a turn is
            // open routes through admission on the same pair instead.
            let applied_in_place = runtime.as_ref().is_some_and(|driver| {
                driver.apply_options(crate::driver::SessionOptions {
                    mode: runtime_mode,
                    model: Some(model_id.clone()),
                    reasoning_effort: effort.clone(),
                    service_tier: None,
                    context_window: None,
                })
            });
            if applied_in_place || !interrupted {
                // A later resume replays the ticket — keep its stored
                // selection in step with what the session now runs.
                self.boss.update_employee_ticket(session_id, |ticket| {
                    ticket.provider = provider;
                    ticket.model = model_id.clone();
                    ticket.reasoning_effort = effort.clone();
                })?;
                let mut state = self.task_state.lock();
                let session = state
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == session_id)
                    .ok_or_else(|| anyhow!("employee session is missing"))?;
                session.provider = provider;
                session.model = Some(model_id.clone());
                session.reasoning_effort = effort.clone();
                session.auto_route = false;
                session.route_decision = None;
                session.updated_at = crate::model::unix_time();
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
                drop(state);
                if !applied_in_place {
                    // An idle runtime that refused is rebuilt on the next
                    // prompt — the stored options drive the cold start.
                    let removed = self.remove_runtime(session_id, None, false);
                    drop_detached(removed);
                }
                if interrupted {
                    // Cut the open turn so the retune takes effect now.
                    // The daemon-interrupt mark makes its settle record
                    // as an intentional interruption, and the parked
                    // continuation drains right behind it.
                    self.agent.expect_daemon_interrupt(session_id);
                    if let Some(driver) = &runtime {
                        driver.cancel();
                    }
                    self.queue_agent_prompt(session_id, continuation, caller, events)?;
                }
                return Ok(waku_protocol::boss::BossResult::Saved);
            }
        }
        if interrupted {
            // Close the turn the reconfigure cut — the torn-down runtime's
            // own settle lands stale and would leave it open forever.
            record_daemon_interrupt(&self.task_state, &self.task_store, session_id, None)?;
        }
        let removed = self.remove_runtime(session_id, None, false);
        drop_detached(removed);
        self.requeue_employee(session_id, caller, |ticket, started| {
            ticket.provider = provider;
            ticket.model = model_id.clone();
            ticket.reasoning_effort = effort.clone();
            ticket.service_tier = None;
            // The turn this reconfigure cut answers with a continuation
            // note behind whatever parked — a never-started shell has no
            // turn to pick back up.
            if started && interrupted {
                ticket.pending_prompts.push(continuation.clone());
            }
        })?;
        Ok(waku_protocol::boss::BossResult::Saved)
    }

    /// Re-enter an employee into admission — resurrection and `setModel`
    /// share it. The durable transition lands first (queued, new
    /// generation, tail sequence); the caller then tears down the old
    /// runtime and releases the previous generation's claims, so a crash
    /// leaves a queued ticket rather than a silently dead slot. Prompts
    /// parked for the old lifetime move onto the ticket's pending list —
    /// ahead of whatever this requeue appends — and their mirrored chips
    /// leave the document so dispatch does not deliver them twice.
    pub(super) fn requeue_employee(
        &self,
        session_id: Uuid,
        caller: Option<Uuid>,
        adjust: impl FnOnce(&mut waku_protocol::boss::SummonTicket, bool),
    ) -> anyhow::Result<()> {
        let lifecycle = self.runtime_lifecycles.session(session_id);
        let _owner = lifecycle.lock();
        // Role validation precedes the parked-prompt move so a rejected
        // resume leaves the queue mirror untouched.
        // Human intervention may reopen the latest attempt; autonomous senders
        // retain chain retry limits and reconciliation requirements.
        if caller.is_some() && chain_exec::chain_binding(&self.boss, session_id).is_some() {
            bail!("chain attempts requeue through chain controls; direct resume requires a human");
        }
        self.boss.ensure_employee_role(session_id)?;
        if let Some(reason) = self
            .boss
            .document()
            .employee_prompt_control(session_id)
            .reason
        {
            bail!("{reason}");
        }
        let (base, started) = self.ticket_base_for(session_id)?;
        if started
            && self.verify_employee_launches()
            && let Err(error) = self.check_employee_workspace(session_id, &base)
        {
            if let Some(employee) = self.boss.employee(session_id)
                && let Some(ticket) = employee.ticket.as_ref()
            {
                self.record_employee_failure(
                    &employee,
                    ticket,
                    employee_admission::failure_reason(&error),
                )?;
            }
            return Err(error);
        }
        let already_transferred = self
            .boss
            .employee_including_retired(session_id)
            .and_then(|employee| employee.ticket)
            .map(|ticket| ticket.transferred_prompt_ids)
            .unwrap_or_default();
        let parked = {
            let mut state = self.task_state.lock();
            if let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
            {
                self.task_store.hydrate(session)?;
                session
                    .queued_messages
                    .iter()
                    .filter(|queued| {
                        // Boss Chat replies must retain their ID, attachments,
                        // and request fence at the normal queue dispatch boundary.
                        queued.is_agent_owned()
                            && self.boss.chat_prompt_status(queued.id).is_none()
                            && !already_transferred.contains(&queued.id)
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            }
        };
        let ids = parked.iter().map(|queued| queued.id).collect::<Vec<_>>();
        let (_employee, stale_reservations) =
            self.boss.requeue_employee(session_id, base, |ticket| {
                if !parked.is_empty() {
                    let mut combined = parked
                        .iter()
                        .map(|queued| queued.content.clone())
                        .collect::<Vec<_>>();
                    combined.extend(std::mem::take(&mut ticket.pending_prompts));
                    ticket.pending_prompts = combined;
                    ticket.transferred_prompt_ids.extend(ids.iter().copied());
                }
                adjust(ticket, started);
            })?;
        _owner.set(None);
        self.agent.clear_session(session_id);
        // The accepted ticket is authoritative. Failed cleanup is retried by
        // dispatch, which still holds the lifecycle lock before any launch.
        if let Err(error) = self.consume_transferred_prompts(session_id) {
            eprintln!("could not clean transferred employee prompts: {error:#}");
        }
        for reservation in stale_reservations {
            if let Ok(broker) = self.resource_broker() {
                broker.release_admission(session_id, reservation);
            }
        }
        self.wake_summon_queue();
        Ok(())
    }

    /// Remove source queue entries only after the ticket owns their content.
    fn consume_transferred_prompts(&self, session_id: Uuid) -> anyhow::Result<()> {
        let ids = self
            .boss
            .employee(session_id)
            .and_then(|employee| employee.ticket)
            .map(|ticket| ticket.transferred_prompt_ids)
            .unwrap_or_default();
        let mut state = self.task_state.lock();
        if let Some(session) = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
        {
            self.task_store.hydrate(session)?;
            let archived = session.archived_at.take().is_some();
            let previous_count = session.queued_messages.len();
            session
                .queued_messages
                .retain(|queued| !ids.contains(&queued.id));
            // A failed save may already have removed the entries in memory.
            // Persist again while the ticket still records the transfer.
            if archived || previous_count != session.queued_messages.len() || !ids.is_empty() {
                state.mark_session_dirty(session_id);
                self.task_store.save(&mut state)?;
            }
        }
        Ok(())
    }

    /// `resume`: re-admit an interrupted employee in place. The resume is
    /// the ordinary requeue — same capacity admission, same parked-prompt
    /// merge, same adopted-worktree refusal — with the ticket adjusting
    /// to carry a synthesized "verify and continue" prompt ahead of
    /// whatever parked at expiry, plus the resume count and the cause it
    /// answered. The note leads because the queued prompts were written
    /// for a context the interruption severed: the employee verifies its
    /// partial work before any parked instruction runs, and the parked
    /// set drains behind it in order. A live record refuses: prompts
    /// reach it directly.
    pub(super) fn resume_employee(
        &self,
        session_id: Uuid,
        caller: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let employee = self
            .boss
            .employee_including_retired(session_id)
            .ok_or_else(|| anyhow!("{session_id} is not a Boss employee"))?;
        if !employee.expired() {
            bail!("employee {session_id} is still live — prompt it instead of resuming");
        }
        let expiry = employee.expiry.as_ref();
        let cause = expiry
            .map(|expiry| expiry.cause)
            .unwrap_or(waku_protocol::boss::ExpiryCause::Finished);
        let mut prompt = format!(
            "You were interrupted — {}. Verify the state of your partial work before continuing where it left off.",
            cause.describe()
        );
        if let Some(question) = expiry.and_then(|expiry| expiry.pending_question.as_deref()) {
            prompt.push_str(&format!(" Your unanswered question was: \"{question}\""));
        }
        self.requeue_employee(session_id, caller, |ticket, _started| {
            ticket.pending_prompts.insert(0, prompt.clone());
            ticket.resume_count = ticket.resume_count.saturating_add(1);
            ticket.last_resumed_cause = Some(cause);
        })
    }

    /// A synthesized ticket for employees whose records predate admission
    /// tickets — a pre-queue summon requeuing for a prompt or a model
    /// change. `requeue_employee` keeps a real ticket when one exists;
    /// this fills the gap with the session's resolved state. The bool is
    /// whether the session ever started — it decides whether requeued
    /// prompts fold into the original envelope or replay as new turns.
    pub(super) fn ticket_base_for(
        &self,
        session_id: Uuid,
    ) -> anyhow::Result<(waku_protocol::boss::SummonTicket, bool)> {
        let (provider, model, effort, project, workspace, base_branch, started) = {
            let mut state = self.task_state.lock();
            let index = state
                .sessions
                .iter()
                .position(|session| session.id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            self.task_store.hydrate(&mut state.sessions[index])?;
            let session = &state.sessions[index];
            let project = state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)
                .map(|project| project.path.display().to_string())
                .unwrap_or_default();
            // A worktree a later summon adopted is no longer this
            // employee's to resume — revival would land it in somebody
            // else's checkout, so the requeue refuses and the transcript
            // stays read-only history.
            if let SessionWorkspace::Worktree {
                adopted_by: Some(adopter),
                ..
            } = &session.workspace
            {
                let adopter = state
                    .sessions
                    .iter()
                    .find(|session| &session.id == adopter)
                    .and_then(|session| self.boss.employee(session.id))
                    .map(|employee| employee.identity.name)
                    .unwrap_or_else(|| "another employee".to_owned());
                bail!(
                    "the employee's worktree was adopted by {adopter}; summon a fresh employee instead of resuming it"
                );
            }
            let (workspace, base_branch) = match &session.workspace {
                SessionWorkspace::Worktree { base_branch, .. } => {
                    (AgentWorkspace::Worktree, base_branch.clone())
                }
                _ => (AgentWorkspace::Local, None),
            };
            (
                session.provider,
                session.model.clone(),
                session.reasoning_effort.clone(),
                project,
                workspace,
                base_branch,
                session.has_started(),
            )
        };
        let local_write_approved = self
            .boss
            .employee_including_retired(session_id)
            .and_then(|employee| employee.ticket)
            .filter(|ticket| {
                ticket.project == project && ticket.workspace == Some(AgentWorkspace::Local)
            })
            .and_then(|ticket| ticket.local_write_approved);
        let model = model
            .or_else(|| {
                let catalog = crate::model_catalog::cached_models(provider)
                    .unwrap_or_else(|| crate::model_catalog::fallback_models(provider));
                catalog
                    .iter()
                    .find(|entry| entry.is_default)
                    .or_else(|| catalog.first())
                    .map(|entry| entry.id.clone())
            })
            .ok_or_else(|| anyhow!("could not resolve a concrete model for re-admission"))?;
        Ok((
            waku_protocol::boss::SummonTicket {
                local_write_approved,
                checks: Vec::new(),
                sequence: 0,
                generation: 0,
                provider,
                model,
                reasoning_effort: effort,
                service_tier: None,
                prompt: String::new(),
                project,
                workspace: Some(workspace),
                base_branch,
                adopt_worktree: None,
                resources: waku_protocol::resources::ResourceSet::default(),
                allow_burst: false,
                human_interaction: false,
                force_start: false,
                composer_receipts: Vec::new(),
                assistant_prompt: None,
                internal_research: false,
                full_access: false,
                pending_prompts: Vec::new(),
                transferred_prompt_ids: Vec::new(),
                group_id: None,
                priority: None,
                outcome_id: None,
                reservation: None,
                pending_resources: None,
                pending_reservation: None,
                blocked_by: Vec::new(),
                dispatch_event: None,
                interruptions: Vec::new(),
                resume_count: 0,
                last_resumed_cause: None,
            },
            started,
        ))
    }

    /// Catalog validation shared by `setModel` on queued and working
    /// employees — the provider's catalog must list the model and any
    /// pinned effort. Returns the catalog's own model id plus the
    /// resolved effort pin, so callers store the resolved id rather
    /// than the caller's alias. An unnamed effort still resolves inside
    /// the model's ladder — a packed alias (`swe-2-high`) carries its
    /// own rung, then the model's declared default or first option —
    /// so a reconfigure never leaves the provider thread's stale effort
    /// standing; a model without a ladder keeps the provider default.
    pub(super) fn validate_employee_model(
        &self,
        provider: ProviderKind,
        model: &str,
        reasoning_effort: Option<String>,
    ) -> anyhow::Result<(String, Option<String>)> {
        let catalog = crate::model_catalog::cached_models(provider)
            .unwrap_or_else(|| crate::model_catalog::fallback_models(provider));
        let selected =
            waku_protocol::model_catalog::packed_catalog_model(&catalog, model, provider)
                .ok_or_else(|| {
                    anyhow!(
                        "model {model:?} is not listed for {}",
                        provider.display_name()
                    )
                })?;
        let effort = match reasoning_effort {
            Some(effort) if effort != "default" => {
                if !selected
                    .model
                    .reasoning_efforts
                    .iter()
                    .any(|option| option.id == effort)
                {
                    bail!("reasoning effort is not supported by model {model:?}");
                }
                Some(effort)
            }
            None => waku_protocol::model_catalog::packed_suffix_reasoning_effort(
                &selected.suffix,
                &selected.model.reasoning_efforts,
            ),
            Some(_) => None,
        }
        .or_else(|| {
            selected.model.default_reasoning_effort.clone().or_else(|| {
                selected
                    .model
                    .reasoning_efforts
                    .first()
                    .map(|option| option.id.clone())
            })
        });
        Ok((selected.model.id.clone(), effort))
    }

    /// Interrupt delivery for an employee's report: steer into the
    /// supervisor's open turn when its runtime can take one, else park a
    /// hidden prompt that drains when the turn settles.
    pub(super) fn deliver_employee_report(
        &self,
        target: Uuid,
        prompt: String,
        sender: Uuid,
        report_trigger: Option<crate::model::ReportTrigger>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        self.deliver_employee_report_with_id(target, prompt, sender, report_trigger, None, events)
    }

    pub(super) fn deliver_employee_report_with_id(
        &self,
        target: Uuid,
        prompt: String,
        sender: Uuid,
        report_trigger: Option<crate::model::ReportTrigger>,
        queued_id: Option<Uuid>,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        let report_trigger = report_trigger.map(|mut trigger| {
            if let Some(id) = queued_id {
                trigger.event_id = id;
            }
            trigger
        });
        let report_trigger = report_trigger.map(|mut trigger| {
            let state = self.task_state.lock();
            trigger.reference_context = state
                .sessions
                .iter()
                .find(|session| session.id == sender)
                .and_then(|session| {
                    state
                        .projects
                        .iter()
                        .find(|project| project.id == session.project_id)
                        .map(|project| crate::model::ReferenceContext {
                            project_root: project.path.clone(),
                            worktree: session.workspace.path().map(Path::to_path_buf),
                        })
                });
            trigger
        });
        if self.boss.is_boss(target) || self.boss.is_chat_coordinator(target)
            || employee_update_streaming(target, Some(sender), &self.agent, &self.boss)
        {
            return self.queue_agent_prompt_with_id(
                target,
                prompt,
                Some(sender),
                true,
                queued_id,
                report_trigger,
                events,
            );
        }
        let driver = self
            .sessions
            .lock()
            .get(&target)
            .map(|entry| entry.driver.clone());
        if let Some(driver) = driver
            && self.agent.has_open_turn(target)
            && driver.supports_steer()
        {
            if let Some(id) = queued_id {
                mirror_agent_queued_prompt(
                    &self.task_state,
                    &self.task_store,
                    target,
                    id,
                    &prompt,
                    Some(sender),
                    true,
                    report_trigger.clone(),
                )?;
            }
            let transport = agent_prompt_envelope(&self.task_state, target, Some(sender), &prompt);
            self.agent.record_pending_steer(
                target,
                crate::agent::AgentPrompt {
                    prompt: prompt.clone(),
                    transport: transport.clone(),
                    sender: Some(sender),
                    // Durable completion reports retain their mirrored id
                    // until the provider accepts this steer.
                    queued_id,
                    submission_id: None,
                    context: None,
                    hidden: true,
                    report_trigger: report_trigger.map(|mut trigger| {
                        trigger.boundary = crate::model::ReportTriggerBoundary::Steer;
                        trigger
                    }),
                },
            );
            driver.steer(transport.unwrap_or(prompt));
            return Ok(());
        }
        self.queue_agent_prompt_with_id(
            target,
            prompt,
            Some(sender),
            true,
            queued_id,
            report_trigger,
            events,
        )
    }
}

/// The deterministic queue identity for one reminder batch — every covered
/// task's unattended period and last delivered reminder, independent of the
/// Boss session it targets. A re-scan over an unchanged batch reproduces the
/// same request ID. A new period or changed task set starts a new request.
pub(super) fn outcome_reminder_batch(
    outcomes: &[waku_protocol::boss::BossOutcome],
    due: &[Uuid],
) -> Uuid {
    let mut material = Vec::new();
    let mut stamps: Vec<(Uuid, u64, u64)> = due
        .iter()
        .filter_map(|id| outcomes.iter().find(|task| task.id == *id))
        .map(|task| {
            (
                task.id,
                task.unattended_since.unwrap_or_default(),
                task.last_reminder
                    .as_ref()
                    .map(|reminder| reminder.at)
                    .unwrap_or_default(),
            )
        })
        .collect();
    stamps.sort();
    for (id, since, reminded_at) in stamps {
        material.extend_from_slice(id.as_bytes());
        material.extend_from_slice(&since.to_be_bytes());
        material.extend_from_slice(&reminded_at.to_be_bytes());
    }
    Uuid::new_v5(&Uuid::NAMESPACE_URL, &material)
}

pub(super) const OUTCOME_REMINDER_HEADER: &str =
    "These tasks have no active assignment or recorded waiting reason:\n";

/// Rebuild from current state, restricted to the unattended periods this
/// notification covers. A later period owns its own grace and reminder.
pub(super) fn outcome_reminder_prompt(
    document: &waku_protocol::boss::BossState,
    references: &[crate::model::OutcomeReminderTask],
    now: u64,
) -> Option<String> {
    let lines: Vec<_> = references
        .iter()
        .filter_map(|reference| {
            let task = document
                .outcomes
                .iter()
                .find(|task| task.id == reference.task_id)?;
            if task.unattended_attention_at().is_some()
                || task.unattended_since != Some(reference.unattended_since)
                || !task.reminder_eligible(&document.employees, &document.chains, now)
                || task.last_activity_at != reference.last_activity_at
            {
                return None;
            }
            // An unhandled chain exception is what keeps this outcome
            // eligible — name the stall first, then the latest handoff
            // intent, before falling back to ownership labels.
            let latest = document
                .chains
                .iter()
                .filter(|chain| chain.request.outcome_id == task.id)
                .filter_map(|chain| chain.attention.as_ref())
                .filter(|attention| attention.handled_at.is_none())
                .next_back()
                .map(|attention| format!("chain paused — {}", attention.reason))
                .or_else(|| {
                    task.handoffs
                        .last()
                        .map(|handoff| format!("latest: {}", handoff.intent))
                })
                .unwrap_or_else(|| {
                    if task.assignments.is_empty()
                        && !document
                            .chains
                            .iter()
                            .any(|chain| chain.request.outcome_id == task.id)
                    {
                        "no work assigned yet".to_string()
                    } else {
                        "no live work".to_string()
                    }
                });
            let unattended = outcome_reminder_duration(
                now.saturating_sub(reference.unattended_since.max(task.last_activity_at)),
            );
            Some(format!(
                "• {} — unattended {unattended}; {latest}",
                task.outcome
            ))
        })
        .collect();
    (!lines.is_empty()).then(|| format!("{OUTCOME_REMINDER_HEADER}{}", lines.join("\n")))
}

/// A compact "for 2h 5m"-style label for a reminder's unattended stretch.
fn outcome_reminder_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    match (hours, minutes) {
        (0, 0) => "under a minute".to_string(),
        (0, minutes) => format!("for {minutes}m"),
        (hours, 0) => format!("for {hours}h"),
        (hours, minutes) => format!("for {hours}h {minutes}m"),
    }
}
