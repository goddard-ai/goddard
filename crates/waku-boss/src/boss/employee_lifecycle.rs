//! Employee interruption, expiry, and retirement. Expiry commits assignment and report state together.

use super::admission::{record_wave_outcome, wave_member_in_flight};
use super::assignments::{record_assignment_reopened, record_assignment_settle};
use super::*;
use anyhow::bail;
use uuid::Uuid;
use waku_protocol::boss::{
    BossEmployee, EmployeeExpiry, EmployeeGoal, EmployeeLifecycle, EmployeeSettle, ExpiryCause,
    INTERRUPTION_HISTORY_CAP, InterruptionRecord, WaveMemberOutcome,
};

/// The effects the daemon applies after expiry and outcome bookkeeping commit.
#[derive(Debug)]
pub struct EmployeeCompletion {
    pub reservations: Vec<Uuid>,
    pub assignment: AssignmentFinish,
    pub report_id: Option<Uuid>,
}

const EMPLOYEE_RETIREMENT_SECONDS: u64 = 60 * 60;
const GOAL_RETIREMENT_SECONDS: u64 = 24 * 60 * 60;

impl BossService {
    pub fn set_employee_expired_at(&self, session_id: Uuid, at: u64) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(employee) = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
            {
                employee.set_lifecycle(EmployeeLifecycle::Expired, at);
                employee.expired_at = Some(at);
            }
            Ok(())
        })
    }

    pub fn recover_interrupted(&self) {
        let entries: Vec<BossEmployee> = {
            let ids = self.interrupted.lock().clone();
            let state = self.state.lock();
            state
                .employees
                .iter()
                .filter(|entry| ids.contains(&entry.session_id))
                .cloned()
                .collect()
        };
        if entries.is_empty() {
            return;
        }
        if let Some(recover) = self.recover_employee.lock().clone() {
            let _ = std::thread::Builder::new()
                .name("boss-recover-employees".into())
                .spawn(move || {
                    for entry in entries {
                        if let Err(error) = recover(entry.session_id) {
                            eprintln!(
                                "could not recover interrupted employee {}: {error:#}",
                                entry.session_id
                            );
                        }
                    }
                });
        }
    }

    /// A provider settle ended the employee's turn — the forwarder
    /// reports how it ended so the finish can classify the expiry
    /// legibly (`EmployeeSettle` → `ExpiryCause`). A queued ticket owns
    /// no live turn, so a settle arriving for one belongs to the previous
    /// generation's dying runtime — it is dropped, not settled.
    pub fn note_settled(&self, session: Uuid, runtime: Uuid, settle: EmployeeSettle) {
        // A settle from a runtime the daemon retired is stale — a ticket
        // parked behind admission has no live turn to finish. Legacy
        // ticketless `queued` records still own a runtime, so theirs land.
        if !self.employee(session).is_some_and(|entry| {
            !entry.expired()
                && !entry.workspace_transition
                && !(entry.lifecycle() == EmployeeLifecycle::Queued && entry.ticket.is_some())
        }) {
            return;
        }
        if let Some(finish) = self.finish_employee.lock().clone() {
            // Never join or shut down a driver from its own forwarder.
            let _ = std::thread::Builder::new()
                .name("boss-employee-finish".into())
                .spawn(move || {
                    if let Err(error) = finish(session, runtime, settle) {
                        eprintln!("could not settle Boss employee {session}: {error:#}");
                    }
                });
        }
    }

    /// Return an expired employee to duty — the boss may send a finished
    /// employee another prompt rather than summoning a replacement. The
    /// state update notifies clients, so the sidebar's finished list gives
    /// the row back to the working set as soon as a prompt lands.
    /// Non-employees and employees still on the clock return `false`.
    pub fn resurrect(&self, session: Uuid) -> anyhow::Result<bool> {
        let mut revived = false;
        self.update(|state| {
            if !state
                .employees
                .iter()
                .any(|entry| entry.session_id == session)
            {
                if let Some(index) = state
                    .retired_employees
                    .iter()
                    .position(|entry| entry.session_id == session)
                {
                    let mut entry = state.retired_employees[index].clone();
                    if state
                        .employees
                        .iter()
                        .any(|active| active.identity.name == entry.identity.name)
                    {
                        bail!("name has been reused; summon a new employee");
                    }
                    std::sync::Arc::make_mut(&mut state.retired_employees).remove(index);
                    entry.set_lifecycle(EmployeeLifecycle::Working, 0);
                    entry.expired_at = None;
                    entry.retired_at = None;
                    entry.blocker = None;
                    entry.blocker_event_id = None;
                    entry.cancelled = false;
                    entry.expiry = None;
                    record_assignment_reopened(state, &entry);
                    state.employees.push(entry);
                    wave_member_in_flight(state, session);
                    revived = true;
                    return Ok(());
                }
            }
            if let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session && entry.expired())
            {
                entry.set_lifecycle(EmployeeLifecycle::Working, 0);
                entry.expired_at = None;
                entry.blocker = None;
                entry.blocker_event_id = None;
                entry.cancelled = false;
                entry.expiry = None;
                let snapshot = entry.clone();
                record_assignment_reopened(state, &snapshot);
                revived = true;
            }
            if revived {
                wave_member_in_flight(state, session);
            }
            Ok(())
        })?;
        Ok(revived)
    }

    /// Serialize accepted directions and notification ownership. Supervisory
    /// permissions and the original chat request never move with the controller.
    pub fn with_employee_direction<T>(
        &self,
        caller: Option<Uuid>,
        session: Uuid,
        apply: impl FnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        self.with_operation_lock(|| {
            let controller = caller.filter(|id| self.is_boss(*id) || self.is_chat_coordinator(*id));
            let result = apply()?;
            if let Some(controller) = controller
                && self
                    .employee_including_retired(session)
                    .is_some_and(|e| e.controller_id.unwrap_or(e.supervisor_id) != controller)
            {
                self.update(|state| {
                    let employee = state
                        .employees
                        .iter_mut()
                        .find(|e| e.session_id == session)
                        .or_else(|| {
                            std::sync::Arc::make_mut(&mut state.retired_employees)
                                .iter_mut()
                                .find(|e| e.session_id == session)
                        })
                        .ok_or_else(|| anyhow!("employee missing after control"))?;
                    employee.controller_id = Some(controller);
                    Ok(())
                })?;
            }
            Ok(result)
        })
    }

    /// New employees inherit their summoning supervisor until redirected.
    pub fn report_target(&self, employee: &BossEmployee) -> Option<Uuid> {
        self.report_target_for(employee.controller_id.unwrap_or(employee.supervisor_id))
    }

    /// The supervisor's live session, or the boss session when it cannot
    /// take prompts — the escalation wave-resolution notices share.
    pub fn report_target_for(&self, supervisor: Uuid) -> Option<Uuid> {
        let coordinator_available = (self.is_planning(supervisor)
            || self.is_chat_coordinator(supervisor))
            && self
                .session_active
                .lock()
                .clone()
                .map(|is_active| is_active(supervisor))
                .unwrap_or(true);
        let supervisor_admitted = self.employee(supervisor).is_some_and(|entry| {
            matches!(
                entry.lifecycle(),
                EmployeeLifecycle::Queued
                    | EmployeeLifecycle::Dispatching
                    | EmployeeLifecycle::Working
            )
        });
        if supervisor_admitted || coordinator_available {
            Some(supervisor)
        } else {
            self.document().session_id
        }
    }

    pub fn expire(&self, session: Uuid) -> anyhow::Result<Option<BossEmployee>> {
        let employee = self.begin_finishing(session, false, true, ExpiryCause::Finished)?;
        if employee.is_some() {
            self.complete_expiry(session, None)?;
        }
        Ok(employee)
    }

    /// A supervisor stop marked the employee before teardown — the wave
    /// tally counts the member as cancelled rather than finished. A
    /// cancelled finishing assignment also releases its task's designation
    /// so the task can receive a replacement.
    pub fn mark_cancelled(&self, session: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            let assignment = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .and_then(|entry| {
                    entry.cancelled = true;
                    entry.assignment.clone()
                });
            if assignment.is_some_and(|assignment| assignment.finishes_outcome)
                && let Some(task) = state
                    .outcomes
                    .iter_mut()
                    .find(|task| task.finishing_assignment == Some(session))
            {
                task.finishing_assignment = None;
            }
            Ok(())
        })
    }

    /// Start an employee's teardown: persist `finishing` so the model
    /// slot stays held through shutdown and the release can happen
    /// exactly once. Returns the employee only on the winning
    /// transition — a second finish, a queued cancel, or a settled
    /// generation all see `None`. Queued tickets skip `finishing` and
    /// expire directly: they hold no capacity to release.
    ///
    /// `failed` is the session-side terminal verdict the Boss document
    /// cannot see (`SessionStatus::Failed`). The transition is the point
    /// of no return — a `finishing` record always settles into `expired`
    /// through the tail or recovery — so the wave member's outcome lands
    /// in the same durable write, and an all-terminal wave pushes its
    /// completion notice into the outbox here.
    ///
    /// `drain` marks a settle-triggered finish: while the session's
    /// provider turn is still open — a prompt that landed between the
    /// settle event and this pass, or a parked turn waiting on detached
    /// work — the transition yields and that turn's own settle re-drives
    /// the finish, so expiry never cuts an in-flight tool call. Forced
    /// finishes (a supervisor stop, restart recovery, a failed launch)
    /// pass `false` and tear down immediately.
    ///
    /// `cause` is the daemon's settle classification — the record carries
    /// it on `expiry` so an interruption reads legibly, the wave outcome
    /// counts an interrupted settle as failed, and the ticket's
    /// interruption history appends here so a restart recovering a
    /// `finishing` record never double-counts.
    pub fn begin_finishing(
        &self,
        session: Uuid,
        failed: bool,
        drain: bool,
        cause: ExpiryCause,
    ) -> anyhow::Result<Option<BossEmployee>> {
        let now = waku_protocol::model::unix_time();
        let session_busy = self.session_busy.lock().clone();
        let mut employee = None;
        self.update(|state| {
            if let Some(entry) = state.employees.iter_mut().find(|entry| {
                entry.session_id == session
                    && (!entry.workspace_transition
                        || matches!(cause, ExpiryCause::Restarted | ExpiryCause::Stopped))
                    && matches!(
                        entry.lifecycle(),
                        EmployeeLifecycle::Queued
                            | EmployeeLifecycle::Dispatching
                            | EmployeeLifecycle::Working
                    )
            }) {
                let plan_blocked = entry
                    .plan_readiness
                    .as_ref()
                    .is_some_and(|r| r.phase == waku_protocol::boss::PlanReadinessPhase::Blocked);
                if plan_blocked {
                    entry.blocker_event_id = None;
                    entry.blocker = entry
                        .plan_readiness
                        .as_ref()
                        .and_then(|r| r.failure.as_ref())
                        .map(|error| error.detail.clone());
                }
                let lifecycle = entry.lifecycle();
                // A queued ticket never owns an open turn, so the probe is
                // false for it anyway; a ticket-less `queued` record is a
                // plain working employee and drains like one.
                if drain
                    && session_busy
                        .as_ref()
                        .is_some_and(|is_busy| is_busy(session))
                {
                    return Ok(());
                }
                entry.set_lifecycle(
                    if lifecycle == EmployeeLifecycle::Queued {
                        EmployeeLifecycle::Expired
                    } else {
                        EmployeeLifecycle::Finishing
                    },
                    now,
                );
                // A stop the supervisor already marked outranks whatever
                // settle signal arrived — the record stays terminal.
                let cause = if entry.cancelled {
                    ExpiryCause::Stopped
                } else if plan_blocked && cause == ExpiryCause::Finished {
                    ExpiryCause::Failed
                } else {
                    cause
                };
                entry.expiry = Some(EmployeeExpiry::settle(cause));
                if cause.counts_interruption()
                    && let Some(ticket) = &mut entry.ticket
                {
                    ticket
                        .interruptions
                        .push(InterruptionRecord { cause, at: now });
                    if ticket.interruptions.len() > INTERRUPTION_HISTORY_CAP {
                        let overflow = ticket.interruptions.len() - INTERRUPTION_HISTORY_CAP;
                        ticket.interruptions.drain(..overflow);
                    }
                }
                let outcome = if entry.cancelled {
                    WaveMemberOutcome::Cancelled
                } else if failed || entry.blocker.is_some() || cause.interrupted() {
                    WaveMemberOutcome::Failed
                } else {
                    WaveMemberOutcome::Finished
                };
                let supervisor_id = entry.supervisor_id;
                let group = entry
                    .ticket
                    .as_ref()
                    .and_then(|ticket| ticket.group_id.clone());
                employee = Some(entry.clone());
                if let Some(group) = group {
                    record_wave_outcome(state, &group, session, supervisor_id, outcome, now);
                }
            }
            Ok(())
        })?;
        if employee.is_some() {
            self.reset_context(session);
            self.projects.lock().remove(&session);
            self.interrupted.lock().retain(|id| *id != session);
        }
        Ok(employee)
    }

    /// Commit expiry, assignment history, and the outcome decision together.
    /// Hand back the assignment result and reservation ids still owed a
    /// broker release — the held admission plus a parked update's id —
    /// empty when the slot is already free, so the caller releases
    /// exactly once. `expiry` is the tail's refined settle record —
    /// `None` preserves whatever `begin_finishing` recorded.
    pub fn complete_expiry(
        &self,
        session: Uuid,
        expiry: Option<EmployeeExpiry>,
    ) -> anyhow::Result<EmployeeCompletion> {
        self.complete_expiry_inner(session, expiry, None)
    }

    pub fn complete_expiry_with_report(
        &self,
        session: Uuid,
        expiry: EmployeeExpiry,
        body: String,
        failed: bool,
        final_message: String,
        settle: EmployeeSettle,
    ) -> anyhow::Result<EmployeeCompletion> {
        self.complete_expiry_inner(
            session,
            Some(expiry),
            Some((body, failed, final_message, settle)),
        )
    }

    pub fn pending_completion_reports(&self) -> Vec<waku_protocol::boss::EmployeeCompletionReport> {
        self.state.lock().completion_reports.clone()
    }

    pub fn completion_report_delivered(&self, id: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            state.completion_reports.retain(|report| report.id != id);
            Ok(())
        })
    }

    fn complete_expiry_inner(
        &self,
        session: Uuid,
        expiry: Option<EmployeeExpiry>,
        report: Option<(String, bool, String, EmployeeSettle)>,
    ) -> anyhow::Result<EmployeeCompletion> {
        let now = waku_protocol::model::unix_time();
        let mut completion = EmployeeCompletion {
            reservations: Vec::new(),
            assignment: AssignmentFinish::Quiet,
            report_id: None,
        };
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            let generation = entry.ticket.as_ref().map(|ticket| ticket.generation);
            if report.is_some()
                && let Some(pending) = state.completion_reports.iter().find(|pending| {
                    pending.employee.session_id == session
                        && pending
                            .employee
                            .ticket
                            .as_ref()
                            .map(|ticket| ticket.generation)
                            == generation
                })
            {
                completion.report_id = Some(pending.id);
                completion.assignment = pending.assignment.clone();
                completion.reservations = pending.reservations.clone();
                return Ok(());
            }
            if report.is_some()
                && entry
                    .expiry
                    .as_ref()
                    .is_some_and(|expiry| expiry.completion_report_id.is_some())
            {
                return Ok(());
            }
            let entry = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .expect("employee checked");
            entry.set_lifecycle(EmployeeLifecycle::Expired, now);
            if let Some(expiry) = expiry {
                entry.expiry = Some(expiry);
            }
            if let Some(ticket) = &mut entry.ticket {
                completion.reservations.extend(ticket.reservation.take());
                completion
                    .reservations
                    .extend(ticket.pending_reservation.take());
                ticket.pending_resources = None;
            }
            let report_id = report.as_ref().map(|_| Uuid::new_v4());
            if let Some(expiry) = entry.expiry.as_mut() {
                expiry.completion_report_id = report_id;
            }
            let employee = entry.clone();
            record_assignment_settle(state, &employee, now);
            completion.assignment = Self::finish_assignment(state, &employee, now);
            if let Some((_, _, _, settle)) = &report
                && matches!(completion.assignment, AssignmentFinish::Quiet)
            {
                crate::boss_chat::reserve_chat_recovery(state, &employee,
                    matches!(settle, EmployeeSettle::LaunchFailed));
            }
            crate::boss_chat::reconcile_chat_employee(state, session)?;
            if let Some((body, failed, final_message, settle)) = &report {
                let id = report_id.expect("report identity created with payload");
                completion.report_id = Some(id);
                state
                    .completion_reports
                    .push(waku_protocol::boss::EmployeeCompletionReport {
                        id,
                        settle: *settle,
                        employee: Box::new(employee),
                        assignment: completion.assignment.clone(),
                        body: body.clone(),
                        failed: *failed,
                        final_message: final_message.clone(),
                        reservations: completion.reservations.clone(),
                    });
            }

            Ok(())
        })?;
        Ok(completion)
    }

    /// The employee's admission lifecycle — `lifecycle()` folds legacy
    /// expired-only records into the projection. A `queued` record that
    /// holds no ticket never entered admission (a pre-queue summon or a
    /// malformed document), so it reports `working` like the plain record
    /// it is.
    pub fn employee_lifecycle(&self, session: Uuid) -> Option<EmployeeLifecycle> {
        self.employee(session).map(|entry| {
            if entry.lifecycle() == EmployeeLifecycle::Queued && entry.ticket.is_none() {
                EmployeeLifecycle::Working
            } else {
                entry.lifecycle()
            }
        })
    }

    /// Remove expired errands after one hour and goals after 24 hours.
    /// Their task sessions and retired roster records remain available,
    /// including full transcripts and supervisor-driven resurrection.
    pub fn retire_expired(&self, now: u64) -> anyhow::Result<Vec<BossEmployee>> {
        let _operation = self.operation_lock.lock();
        let retires = |employee: &BossEmployee| {
            employee.expired()
                // A flagged employee is the user's unread backlog — it
                // stays on the roster until unflagged or manually
                // archived, never swept by the hygiene cadence.
                && !employee.needs_attention
                && employee
                    .expired_at
                    .and_then(|expired_at| now.checked_sub(expired_at))
                    .is_some_and(|age| match employee.work_goal {
                        EmployeeGoal::Errand | EmployeeGoal::Assistant | EmployeeGoal::Actor => {
                            age >= EMPLOYEE_RETIREMENT_SECONDS
                        }
                        EmployeeGoal::Goal => age > GOAL_RETIREMENT_SECONDS,
                    })
        };
        // Earlier versions recorded completion only. Give existing history
        // a full retention window starting on the first upgraded sweep.
        let migrate = self
            .state
            .lock()
            .retired_employees
            .iter()
            .any(|e| e.retired_at.is_none());
        if !migrate && !self.state.lock().employees.iter().any(&retires) {
            return Ok(Vec::new());
        }
        let mut retired = Vec::new();
        self.update(|state| {
            let mut keep = Vec::with_capacity(state.employees.len());
            if migrate {
                for entry in std::sync::Arc::make_mut(&mut state.retired_employees) {
                    entry.retired_at.get_or_insert(now);
                }
            }
            for mut employee in state.employees.drain(..) {
                if retires(&employee) {
                    employee.retired_at = Some(now);
                    retired.push(employee.clone());
                    std::sync::Arc::make_mut(&mut state.retired_employees).push(employee);
                } else {
                    keep.push(employee);
                }
            }
            state.employees = keep;
            Ok(())
        })?;
        Ok(retired)
    }

    pub fn retired_employees(&self) -> std::sync::Arc<Vec<BossEmployee>> {
        self.state.lock().retired_employees.clone()
    }

    /// Drop the retired identity only once its task has been removed.
    pub fn forget_retired_employee(&self, session: Uuid, retired_at: u64) -> anyhow::Result<()> {
        self.update(|state| {
            std::sync::Arc::make_mut(&mut state.retired_employees)
                .retain(|e| e.session_id != session || e.retired_at != Some(retired_at));
            Ok(())
        })
    }
}

/// Which employees a restart cut off mid-flight. Queued tickets hold no
/// runtime or claims, so they re-dispatch instead of finishing as
/// interrupted; `dispatching`/`finishing` records reconcile through
/// `recover_interrupted` like working ones. A `queued` record without a
/// ticket is malformed or predates admission — it interrupts like a
/// working record.
pub(super) fn restart_interrupted(employee: &BossEmployee) -> bool {
    if employee.expired() {
        return false;
    }
    employee.lifecycle() != EmployeeLifecycle::Queued || employee.ticket.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use waku_protocol::boss::BossOperation;
    use waku_protocol::boss::SummonTicket;
    use waku_protocol::model::ProviderKind;

    /// The settle path drains rather than cutting a live turn: while the
    /// session's provider turn is still open — a prompt that landed
    /// between the settle event and the finish pass — `expire` leaves the
    /// record working, and the open turn's own settle re-drives the
    /// finish. A forced finish (a supervisor stop) still cuts through.
    #[test]
    fn a_draining_expiry_defers_to_an_open_turn() {
        let root = std::env::temp_dir().join(format!("boss-drain-expiry-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let persona = service.document().personas[0].id;
        let hire = |title: &str| {
            let mut employee = service
                .prepare_employee(
                    boss,
                    Some(persona),
                    title.into(),
                    None,
                    false,
                    EmployeeGoal::Errand,
                    None,
                )
                .unwrap();
            employee.set_lifecycle(EmployeeLifecycle::Working, 1);
            let session_id = employee.session_id;
            service
                .update(|state| {
                    state.employees.push(employee);
                    Ok(())
                })
                .unwrap();
            session_id
        };
        let busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let probe = busy.clone();
        service.set_session_busy(std::sync::Arc::new(move |_| {
            probe.load(std::sync::atomic::Ordering::SeqCst)
        }));

        let draining = hire("Drain");
        assert!(service.expire(draining).unwrap().is_none());
        assert_eq!(
            service.employee_lifecycle(draining),
            Some(EmployeeLifecycle::Working),
            "an in-flight turn holds the ticket at working"
        );

        let forced = hire("Force");
        assert!(
            service
                .begin_finishing(forced, false, false, ExpiryCause::Finished)
                .unwrap()
                .is_some(),
            "a forced finish ignores the open turn"
        );
        assert_eq!(
            service.employee_lifecycle(forced),
            Some(EmployeeLifecycle::Finishing)
        );

        // The deferred employee's turn settles: the next finish pass
        // completes the expiry.
        busy.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(service.expire(draining).unwrap().is_some());
        assert!(service.employee(draining).unwrap().expired());
        fs::remove_dir_all(root).unwrap();
    }

    /// The settle classification rides the record and the ticket: an
    /// interruption appends to the ticket's history, a clean finish
    /// records `finished` without one, a marked stop stays `stopped`
    /// whatever the caller reported, and re-admission clears the record
    /// with the rest of the old admission's flags.
    #[test]
    fn an_expiry_records_its_cause_on_the_ticket() {
        let root = std::env::temp_dir().join(format!("boss-expiry-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let persona = service.document().personas[0].id;
        let ticket = || SummonTicket {
            local_write_approved: None,
            checks: Vec::new(),
            sequence: 0,
            generation: 1,
            provider: ProviderKind::Codex,
            model: "gpt-5.5".into(),
            reasoning_effort: None,
            service_tier: None,
            prompt: "do it".into(),
            project: "/tmp".into(),
            workspace: None,
            base_branch: None,
            adopt_worktree: None,
            resources: waku_protocol::resources::ResourceSet::default(),
            allow_burst: false,
            human_interaction: false,
            force_start: false,
            composer_receipts: Vec::new(),
            assistant_prompt: None,
            internal_research: false,
            assistant_full_access: None,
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
        };
        let member = |title: &str| {
            service
                .prepare_employee(
                    boss,
                    Some(persona),
                    title.into(),
                    None,
                    false,
                    EmployeeGoal::Errand,
                    None,
                )
                .unwrap()
        };

        let interrupted = member("Crash");
        service
            .enqueue_ticket(interrupted.clone(), ticket())
            .unwrap();
        service
            .begin_finishing(interrupted.session_id, false, false, ExpiryCause::Restarted)
            .unwrap();
        service
            .complete_expiry(interrupted.session_id, None)
            .unwrap();
        let record = service.employee(interrupted.session_id).unwrap();
        let expiry = record.expiry.as_ref().unwrap();
        assert_eq!(expiry.cause, ExpiryCause::Restarted);
        assert!(expiry.resumable);
        let interruptions = &record.ticket.as_ref().unwrap().interruptions;
        assert_eq!(interruptions.len(), 1);
        assert_eq!(interruptions[0].cause, ExpiryCause::Restarted);

        let clean = member("Done");
        service.enqueue_ticket(clean.clone(), ticket()).unwrap();
        service
            .begin_finishing(clean.session_id, false, false, ExpiryCause::Finished)
            .unwrap();
        service.complete_expiry(clean.session_id, None).unwrap();
        let record = service.employee(clean.session_id).unwrap();
        assert_eq!(record.expiry.as_ref().unwrap().cause, ExpiryCause::Finished);
        assert!(record.ticket.as_ref().unwrap().interruptions.is_empty());

        // A marked stop classifies `stopped` even when the caller
        // reported a clean settle — the flag is the durable intent.
        let stopped = member("Halt");
        service.enqueue_ticket(stopped.clone(), ticket()).unwrap();
        service.mark_cancelled(stopped.session_id).unwrap();
        service
            .begin_finishing(stopped.session_id, false, false, ExpiryCause::Finished)
            .unwrap();
        service.complete_expiry(stopped.session_id, None).unwrap();
        let record = service.employee(stopped.session_id).unwrap();
        let expiry = record.expiry.as_ref().unwrap();
        assert_eq!(expiry.cause, ExpiryCause::Stopped);
        // An intentional stop is still resumable — the flag is
        // terminal only for the admission it ended.
        assert!(expiry.resumable);
        assert!(record.ticket.as_ref().unwrap().interruptions.is_empty());

        // Re-admission clears the settle record with blocker/cancelled;
        // the ticket's interruption history survives the requeue.
        service
            .requeue_employee(interrupted.session_id, ticket(), |_| {})
            .unwrap();
        let record = service.employee(interrupted.session_id).unwrap();
        assert!(record.number.is_some());
        assert_ne!(record.number, record.ticket.as_ref().map(|t| t.sequence));
        assert!(record.expiry.is_none());
        assert_eq!(record.ticket.as_ref().unwrap().interruptions.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retirement_releases_employee_name_and_keeps_roster_persisted() {
        let root = std::env::temp_dir().join(format!("boss-retire-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let state = service.document();
        let employee = service
            .prepare_employee(
                boss,
                Some(state.personas[0].id),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        let session_id = employee.session_id;
        let name = employee.identity.name.clone();
        service
            .update(|state| {
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        service.expire(session_id).unwrap();
        service
            .update(|state| {
                state.employees[0].expired_at = Some(100);
                Ok(())
            })
            .unwrap();

        assert!(service.retire_expired(3_699).unwrap().is_empty());
        assert!(service.is_employee(session_id));
        let retired = service.retire_expired(3_700).unwrap();
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].identity.name, name);
        assert!(!service.is_employee(session_id));
        let mut cursor = service.document().name_cursor;
        assert_eq!(
            employee_human_name(
                EMPLOYEE_NAMES
                    .iter()
                    .copied()
                    .filter(|candidate| *candidate != name),
                &mut cursor,
            ),
            name,
            "the released name can be assigned again"
        );

        let restored = BossService::open(root.clone()).unwrap();
        assert!(!restored.is_employee(session_id));
        assert_eq!(
            restored
                .employee_including_retired(session_id)
                .unwrap()
                .retired_at,
            Some(3_700)
        );
        // A legacy record has no trustworthy retirement timestamp.
        restored
            .update(|state| {
                std::sync::Arc::make_mut(&mut state.retired_employees)[0].retired_at = None;
                Ok(())
            })
            .unwrap();
        restored.retire_expired(9_000).unwrap();
        restored.retire_expired(9_001).unwrap();
        assert_eq!(
            restored
                .employee_including_retired(session_id)
                .unwrap()
                .retired_at,
            Some(9_000)
        );
        let handle = restored
            .employee_including_retired(session_id)
            .unwrap()
            .handle();
        assert!(handle.contains('#'));
        assert!(restored.inspect_employee(None, &name).is_err());
        assert!(
            restored
                .inspect_employee(Some(Uuid::new_v4()), &handle)
                .is_err()
        );
        assert!(restored.resurrect(session_id).unwrap());
        assert_eq!(
            restored.inspect_employee(None, &handle).unwrap().session_id,
            session_id
        );
        assert!(restored.is_employee(session_id));
        assert_eq!(restored.employee(session_id).unwrap().retired_at, None);
        assert_eq!(restored.employee(session_id).unwrap().identity.name, name);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retired_employee_cannot_revive_after_its_name_is_reused() {
        let root = std::env::temp_dir().join(format!("boss-revive-reused-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        let old_id = employee.session_id;
        let old_name = employee.identity.name.clone();
        service
            .update(|state| {
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        service.expire(old_id).unwrap();
        service
            .update(|state| {
                state.employees[0].expired_at = Some(1);
                Ok(())
            })
            .unwrap();
        assert_eq!(service.retire_expired(3_601).unwrap().len(), 1);
        let mut replacement = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "New job".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        replacement.identity.name = old_name;
        service
            .update(|state| {
                state.employees.push(replacement);
                Ok(())
            })
            .unwrap();
        let error = service.resurrect(old_id).unwrap_err().to_string();
        assert!(
            error.contains("name has been reused; summon a new employee"),
            "{error}"
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// Goals stay visible for a day, then retire durably without losing
    /// the supervisor's ability to resume their task.
    #[test]
    fn finished_goals_retire_only_after_24_hours() {
        let root = std::env::temp_dir().join(format!("boss-goal-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let state = service.document();
        let employee = service
            .prepare_employee(
                boss,
                Some(state.personas[0].id),
                "Watch".into(),
                None,
                false,
                EmployeeGoal::Goal,
                None,
            )
            .unwrap();
        let session_id = employee.session_id;
        service
            .update(|state| {
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        service.expire(session_id).unwrap();
        service
            .update(|state| {
                state.employees[0].expired_at = Some(100);
                Ok(())
            })
            .unwrap();

        assert!(
            service
                .retire_expired(100 + 23 * 60 * 60)
                .unwrap()
                .is_empty()
        );
        assert!(service.is_employee(session_id));
        assert!(
            service
                .retire_expired(100 + 24 * 60 * 60)
                .unwrap()
                .is_empty()
        );
        let retired = service.retire_expired(101 + 24 * 60 * 60).unwrap();
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].session_id, session_id);
        assert!(!service.is_employee(session_id));
        let restored = BossService::open(root.clone()).unwrap();
        assert!(!restored.is_employee(session_id));
        assert!(restored.resurrect(session_id).unwrap());
        assert!(restored.is_employee(session_id));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn attention_flag_survives_restart_and_blocks_retirement_until_cleared() {
        let root = std::env::temp_dir().join(format!("boss-attention-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Audit".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        let session_id = employee.session_id;
        service.add_employee(employee).unwrap();
        service.expire(session_id).unwrap();
        service
            .update(|state| {
                let employee = state
                    .employees
                    .iter_mut()
                    .find(|employee| employee.session_id == session_id)
                    .unwrap();
                employee.expired_at = Some(100);
                employee.needs_attention = true;
                Ok(())
            })
            .unwrap();

        let reopened = BossService::open(root.clone()).unwrap();
        let employee = reopened.employee(session_id).unwrap();
        assert!(employee.needs_attention);
        assert_eq!(employee.attention_viewed_at, None);
        assert!(
            reopened
                .retire_expired(100 + EMPLOYEE_RETIREMENT_SECONDS + 1)
                .unwrap()
                .is_empty()
        );
        assert!(reopened.is_employee(session_id));

        assert!(
            reopened
                .handle(
                    Some(Uuid::new_v4()),
                    BossOperation::MarkEmployeeViewed { session_id },
                )
                .is_err()
        );
        assert!(
            reopened
                .handle(
                    Some(Uuid::new_v4()),
                    BossOperation::SetEmployeeAttention {
                        session_id,
                        needs_attention: false,
                    },
                )
                .is_err()
        );
        assert!(reopened.employee(session_id).unwrap().needs_attention);
        reopened
            .handle(None, BossOperation::MarkEmployeeViewed { session_id })
            .unwrap();
        let viewed = reopened.employee(session_id).unwrap();
        assert!(viewed.attention_viewed_at.is_some());

        reopened
            .handle(
                None,
                BossOperation::SetEmployeeAttention {
                    session_id,
                    needs_attention: true,
                },
            )
            .unwrap();
        assert_eq!(
            reopened.employee(session_id).unwrap().attention_viewed_at,
            None
        );
        reopened
            .handle(
                None,
                BossOperation::SetEmployeeAttention {
                    session_id,
                    needs_attention: false,
                },
            )
            .unwrap();
        let retired = reopened
            .retire_expired(100 + EMPLOYEE_RETIREMENT_SECONDS + 1)
            .unwrap();
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].session_id, session_id);
        fs::remove_dir_all(root).unwrap();
    }
}
