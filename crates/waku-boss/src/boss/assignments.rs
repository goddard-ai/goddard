//! Outcome policy and assignment history. Helpers mutate the transaction supplied by the caller.

use super::*;
use anyhow::{anyhow, bail};
use uuid::Uuid;
use waku_protocol::boss::{
    Assignment, AssignmentSettle, AssignmentVerdict, AssistantDelivery, BossEmployee, BossOutcome,
    BossState, CompletionConflict, DEFAULT_AFTER_SUCCESS, EmployeeLifecycle, ExpiryCause,
    HandoffResolution, NewOutcome, OutcomeAssignment, OutcomeHandoff, OutcomeReminder, OutcomeState,
    OutcomeTransition, OutcomeWait, PlanActor,
};

impl BossService {
    /// `createOutcome` — open a daemon-owned outcome assignments can be
    /// assigned to. An empty outcome stays open: completion is always an
    /// explicit act, never an inference from an empty assignment list.
    pub fn create_outcome(
        &self,
        caller: Option<Uuid>,
        title: &str,
        success_criteria: &str,
    ) -> anyhow::Result<BossOutcome> {
        self.require_owner(caller)?;
        let mut task = Self::new_outcome_record(title, success_criteria)?;
        task.reminder_coordinator = caller.filter(|id| self.is_chat_coordinator(*id));
        self.update(|state| {
            state.outcomes.push(task.clone());
            Ok(())
        })?;
        Ok(task)
    }

    /// The shared outcome-record builder — `createOutcome` and a
    /// `newOutcome` summon both produce the same zero-activity open row.
    fn new_outcome_record(title: &str, success_criteria: &str) -> anyhow::Result<BossOutcome> {
        let title = title.trim();
        anyhow::ensure!(!title.is_empty(), "a task needs a title");
        let now = waku_protocol::model::unix_time();
        Ok(BossOutcome {
            id: Uuid::new_v4(),
            outcome: title.to_owned(),
            success_criteria: success_criteria.trim().to_owned(),
            state: OutcomeState::Open,
            finishing_assignment: None,
            handoffs: Vec::new(),
            completion_conflict: None,
            evidence: None,
            plan_id: None,
            waiting: None,
            snoozed_until: None,
            last_activity_at: now,
            unattended_since: None,
            reminder_coordinator: None,
            last_reminder: None,
            created_at: now,
            completed_at: None,
            history: Vec::new(),
            assignments: Vec::new(),
        })
    }

    /// `setOutcomeState` — the audited task lifecycle: `open` tasks close
    /// to `completed`/`cancelled`, and a closed task reopens to `open`.
    /// Completion requires evidence and settles only once every handoff
    /// is resolved — a task never finishes while the boss still holds an
    /// unanswered result. Silent in every direction: transitions update
    /// the record and notify nobody. A `cancelled` transition reports the
    /// live assignments the daemon should stop; a `completed` one reports
    /// only the linked tickets still queued — readiness gates dispatch on
    /// the task staying open, so they could never start.
    pub fn set_outcome_state(
        &self,
        caller: Option<Uuid>,
        outcome: Uuid,
        state: OutcomeState,
        evidence: Option<String>,
    ) -> anyhow::Result<(BossOutcome, Vec<Uuid>)> {
        self.require_owner(caller)?;
        let actor = self.plan_actor(caller);
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        let mut stop = Vec::new();
        self.update(|doc| {
            let entry = doc
                .outcomes
                .iter_mut()
                .find(|entry| entry.id == outcome)
                .ok_or_else(|| anyhow!("unknown outcome {outcome}"))?;
            if entry.state == state {
                bail!("outcome {} is already {}", entry.id, state.label());
            }
            let allowed = matches!(
                (entry.state, state),
                (
                    OutcomeState::Open,
                    OutcomeState::Completed | OutcomeState::Cancelled
                ) | (
                    OutcomeState::Completed | OutcomeState::Cancelled,
                    OutcomeState::Open,
                )
            );
            anyhow::ensure!(
                allowed,
                "outcome {} is {}; reopen it before setting another state",
                entry.id,
                entry.state.label()
            );
            if state == OutcomeState::Completed {
                let evidence = evidence
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                anyhow::ensure!(
                    evidence.is_some(),
                    "completing an outcome requires recorded evidence"
                );
                let pending = entry.pending_handoffs().count();
                anyhow::ensure!(
                    pending == 0,
                    "outcome {} has {pending} unresolved handoff{}",
                    entry.id,
                    if pending == 1 { "" } else { "s" }
                );
                entry.evidence = evidence.map(str::to_owned);
                entry.completed_at = Some(now);
            }
            match state {
                // Parent cancelled during work — remaining work stops;
                // late results become history that cannot revive it.
                OutcomeState::Cancelled => {
                    stop = doc
                        .employees
                        .iter()
                        .filter(|employee| {
                            !employee.expired()
                                && !employee.cancelled
                                && employee
                                    .assignment
                                    .as_ref()
                                    .is_some_and(|assignment| assignment.outcome_id == outcome)
                        })
                        .map(|employee| employee.session_id)
                        .collect();
                }
                // Completion strands only the queue — a linked ticket's
                // readiness can never land under a terminal task. Working
                // and dispatching siblings keep running; their settles
                // land as history like a cancelled parent's do.
                OutcomeState::Completed => {
                    stop = doc
                        .employees
                        .iter()
                        .filter(|employee| linked_queued_ticket(employee, outcome))
                        .map(|employee| employee.session_id)
                        .collect();
                }
                OutcomeState::Open => {}
            }
            entry.state = state;
            entry.unattended_since = None;
            entry.completion_conflict = None;
            entry.last_activity_at = now;
            entry.history.push(OutcomeTransition {
                state,
                at: now,
                actor,
            });
            updated = Some(entry.clone());
            // Every accepted explicit transition — close or reopen —
            // retires the finishing authority chains reserved under the
            // prior state. A reopen must stay meaningful: a finished
            // chain's normalization pass never re-asserts completion.
            for chain in &mut doc.chains {
                if chain.request.outcome_id == outcome {
                    chain.finisher_reserved = false;
                }
            }
            crate::boss_chat::reconcile_chat_outcome(doc, outcome)
        })?;
        Ok((updated.unwrap(), stop))
    }

    /// `resolveHandoff` — settle one pending handoff with the boss's
    /// decision: an assigned follow-up assignment, a dismissal, or a silent
    /// outcome completion with evidence. `completeOutcome` enforces the
    /// same bar `setOutcomeState` does — every other handoff resolved
    /// first — and reports the same stop list: the linked tickets still
    /// queued under the now-terminal task.
    pub fn resolve_handoff(
        &self,
        caller: Option<Uuid>,
        outcome: Uuid,
        handoff: Uuid,
        decision: waku_protocol::boss::HandoffDecision,
    ) -> anyhow::Result<(BossOutcome, Vec<Uuid>)> {
        use waku_protocol::boss::HandoffDecision;
        self.require_owner(caller)?;
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        let mut stop = Vec::new();
        self.update(|state| {
            let entry = state
                .outcomes
                .iter_mut()
                .find(|entry| entry.id == outcome)
                .ok_or_else(|| anyhow!("unknown outcome {outcome}"))?;
            anyhow::ensure!(
                !entry.terminal(),
                "outcome {} is {}; reopen it before resolving its handoffs",
                entry.id,
                entry.state.label()
            );
            let position = entry
                .handoffs
                .iter()
                .position(|known| known.id == handoff)
                .ok_or_else(|| anyhow!("unknown handoff {handoff}"))?;
            anyhow::ensure!(
                entry.handoffs[position].pending(),
                "handoff {handoff} is already resolved"
            );
            if let HandoffDecision::Assign { assignment } = &decision {
                let linked = state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .any(|employee| {
                        employee.session_id == *assignment
                            && employee
                                .assignment
                                .as_ref()
                                .is_some_and(|link| link.outcome_id == outcome)
                    });
                anyhow::ensure!(
                    linked,
                    "assigned employee {assignment} has no assignment on outcome {outcome}"
                );
            }
            entry.handoffs[position].resolution = Some(HandoffResolution {
                decision: decision.clone(),
                at: now,
            });
            entry.last_activity_at = now;
            if let HandoffDecision::CompleteOutcome { evidence } = &decision {
                let evidence = evidence.trim();
                anyhow::ensure!(
                    !evidence.is_empty(),
                    "completing a task requires recorded evidence"
                );
                let pending = entry.pending_handoffs().count();
                anyhow::ensure!(
                    pending == 0,
                    "task {} still has {pending} unresolved handoff{}",
                    entry.id,
                    if pending == 1 { "" } else { "s" }
                );
                entry.state = OutcomeState::Completed;
                entry.completed_at = Some(now);
                entry.completion_conflict = None;
                entry.evidence = Some(evidence.to_owned());
                entry.history.push(OutcomeTransition {
                    state: OutcomeState::Completed,
                    at: now,
                    actor: self.plan_actor(caller),
                });
                // The same retirement a direct `completed` transition
                // performs — a linked ticket's readiness can never land
                // under a terminal task.
                stop = state
                    .employees
                    .iter()
                    .filter(|employee| linked_queued_ticket(employee, outcome))
                    .map(|employee| employee.session_id)
                    .collect();
            }
            updated = Some(entry.clone());
            crate::boss_chat::reconcile_chat_outcome(state, outcome)
        })?;
        Ok((updated.unwrap(), stop))
    }

    /// `setOutcomeWaiting` — record a tracked wait or snooze so unattended
    /// reminders leave a deliberately paused task alone. Clearing both
    /// returns it to ordinary eligibility with a fresh grace period.
    pub fn set_outcome_waiting(
        &self,
        caller: Option<Uuid>,
        outcome: Uuid,
        waiting: Option<OutcomeWait>,
        snoozed_until: Option<u64>,
    ) -> anyhow::Result<BossOutcome> {
        self.require_owner(caller)?;
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        self.update(|state| {
            let entry = state
                .outcomes
                .iter_mut()
                .find(|entry| entry.id == outcome)
                .ok_or_else(|| anyhow!("unknown outcome {outcome}"))?;
            entry.waiting = waiting.map(|mut wait| {
                // The stamp is the persistence's own truth — a carried
                // `recorded_at` never survives the write.
                wait.stamp(now);
                wait
            });
            entry.snoozed_until = snoozed_until;
            if entry.wait_shields(now) {
                entry.unattended_since = None;
            }
            entry.last_activity_at = now;
            updated = Some(entry.clone());
            Ok(())
        })?;
        Ok(updated.unwrap())
    }

    /// `attachPlan` — point a task at an approved plan. The plan stays a
    /// description of the approach; attaching changes no execution state.
    pub fn attach_plan(
        &self,
        caller: Option<Uuid>,
        outcome: Uuid,
        plan: &str,
    ) -> anyhow::Result<BossOutcome> {
        self.require_owner(caller)?;
        let reference = {
            let state = self.state.lock();
            let plan = find_plan(&state.planning, plan)
                .ok_or_else(|| anyhow!("unknown plan \"{plan}\""))?;
            anyhow::ensure!(
                plan.finalized_at.is_some() && !plan.terminal(),
                "plan \"{}\" is not an approved open plan",
                plan.plan_file
            );
            plan.id
        };
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        self.update(|state| {
            let entry = state
                .outcomes
                .iter_mut()
                .find(|entry| entry.id == outcome)
                .ok_or_else(|| anyhow!("unknown outcome {outcome}"))?;
            entry.plan_id = Some(reference);
            entry.last_activity_at = now;
            updated = Some(entry.clone());
            Ok(())
        })?;
        Ok(updated.unwrap())
    }

    /// Resolve an assignment and persist its parent outcome bookkeeping.
    /// New summons use `enqueue_assignment` to commit the parent, employee,
    /// ticket and finishing designation together.
    pub fn assignment_admission(
        &self,
        outcome_id: Option<Uuid>,
        new_outcome: Option<NewOutcome>,
        finishes_outcome: bool,
        after_success: Option<String>,
        prerequisites: Vec<Uuid>,
        plan: Option<Uuid>,
    ) -> anyhow::Result<Option<Assignment>> {
        let mut assignment = None;
        self.update(|state| {
            assignment = Self::resolve_assignment(
                state,
                outcome_id,
                new_outcome,
                finishes_outcome,
                after_success,
                prerequisites,
                plan,
                None,
            )?;
            Ok(())
        })?;
        Ok(assignment)
    }

    pub(super) fn resolve_assignment(
        state: &mut BossState,
        outcome_id: Option<Uuid>,
        new_outcome: Option<NewOutcome>,
        finishes_outcome: bool,
        after_success: Option<String>,
        prerequisites: Vec<Uuid>,
        plan: Option<Uuid>,
        delivery: Option<AssistantDelivery>,
    ) -> anyhow::Result<Option<Assignment>> {
        let report_only = delivery == Some(AssistantDelivery::ReportOnly);
        if delivery.is_some() {
            anyhow::ensure!(
                delivery != Some(AssistantDelivery::Answer),
                "answer delivery is only supported for Assistants"
            );
            anyhow::ensure!(
                outcome_id.is_some() || new_outcome.is_some(),
                "Actor delivery requires an outcome"
            );
            anyhow::ensure!(
                !finishes_outcome,
                "Actor delivery conflicts with finishesOutcome"
            );
            anyhow::ensure!(
                !report_only || after_success.is_none(),
                "reportOnly delivery conflicts with afterSuccess"
            );
        }
        if new_outcome.is_some() {
            anyhow::ensure!(
                outcome_id.is_none(),
                "outcomeId and newOutcome name different parents — pass one"
            );
            anyhow::ensure!(
                prerequisites.is_empty(),
                "a new task has no sibling assignments to wait on"
            );
        }
        let resolved_id;
        if let Some(input) = &new_outcome {
            let mut task = Self::new_outcome_record(&input.outcome, &input.success_criteria)?;
            task.plan_id = plan;
            anyhow::ensure!(
                !finishes_outcome || !task.success_criteria.is_empty(),
                "a finishing assignment requires the task's success criteria to be explicit"
            );
            resolved_id = task.id;
            state.outcomes.push(task);
        } else {
            resolved_id = outcome_id.unwrap_or_default();
        }
        if outcome_id.is_none() && new_outcome.is_none() {
            anyhow::ensure!(
                !finishes_outcome,
                "a finishing assignment requires a task — pass outcomeId or newOutcome"
            );
            anyhow::ensure!(
                after_success.is_none(),
                "afterSuccess applies only to task assignments — pass outcomeId"
            );
            anyhow::ensure!(
                prerequisites.is_empty(),
                "prerequisites apply only to task assignments — pass outcomeId"
            );
            return Ok(None);
        }
        let outcome_id = resolved_id;
        let task = state
            .outcomes
            .iter()
            .find(|task| task.id == outcome_id)
            .ok_or_else(|| anyhow!("unknown task {outcome_id}"))?;
        anyhow::ensure!(
            !task.terminal(),
            "task {outcome_id} is {}; reopen it before assigning new assignments",
            task.state.label()
        );
        let finisher = task.finishing_assignment.and_then(|session| {
            state
                .employees
                .iter()
                .find(|employee| employee.session_id == session)
        });
        let finisher_live =
            finisher.is_some_and(|employee| !employee.expired() && !employee.cancelled);
        if finishes_outcome {
            anyhow::ensure!(
                !state
                    .chains
                    .iter()
                    .any(|chain| chain.request.outcome_id == outcome_id && chain.finisher_reserved),
                "task {outcome_id} has a reserved chain finisher"
            );
            anyhow::ensure!(
                after_success.is_none(),
                "a finishing assignment completes the task silently — it cannot also carry follow-up intent"
            );
            anyhow::ensure!(
                !task.success_criteria.trim().is_empty(),
                "a finishing assignment requires the task's success criteria to be explicit"
            );
            anyhow::ensure!(
                !finisher_live,
                "task {outcome_id} already has a finishing assignment — cancel it or let it settle before designating another"
            );
        } else {
            // The finishing phase keeps its completion contract
            // stable — new ordinary work waits until the attempt
            // resolves or is stopped.
            anyhow::ensure!(
                !finisher_live,
                "task {outcome_id} is in its finishing phase — stop the finishing assignment before assigning more work"
            );
        }
        // Prerequisites must be sibling assignments on this task. A new
        // leaf cannot close a cycle — nothing declared dependents on
        // an employee that does not exist yet.
        for prerequisite in &prerequisites {
            let sibling = state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|employee| employee.session_id == *prerequisite)
                .ok_or_else(|| anyhow!("unknown prerequisite assignment {prerequisite}"))?;
            let belongs = sibling
                .assignment
                .as_ref()
                .is_some_and(|assignment| assignment.outcome_id == outcome_id);
            anyhow::ensure!(
                belongs,
                "prerequisite {prerequisite} is not a assignment of task {outcome_id}"
            );
            anyhow::ensure!(
                !sibling.cancelled,
                "prerequisite {prerequisite} is cancelled — replace it with a new assignment"
            );
        }
        // Meaningful activity: an assignment restarts the task's
        // unattended clock.
        if let Some(entry) = state
            .outcomes
            .iter_mut()
            .find(|entry| entry.id == outcome_id)
        {
            entry.last_activity_at = waku_protocol::model::unix_time();
            entry.unattended_since = None;
        }
        if let Some(input_plan) = plan
            && let Some(entry) = state
                .outcomes
                .iter_mut()
                .find(|entry| entry.id == outcome_id)
            && entry.plan_id.is_none()
        {
            entry.plan_id = Some(input_plan);
        }
        Ok(Some(Assignment {
            outcome_id,
            delivery,
            after_success: if finishes_outcome || report_only {
                String::new()
            } else {
                let intent = after_success.unwrap_or_default();
                let intent = intent.trim();
                if intent.is_empty() {
                    DEFAULT_AFTER_SUCCESS.to_owned()
                } else {
                    intent.to_owned()
                }
            },
            finishes_outcome,
            prerequisites,
        }))
    }

    /// Update the finishing designation for an existing assignment. New summons
    /// set it in `enqueue_assignment`'s transaction. A fresh designation clears
    /// the previous completion conflict: the boss has chosen the next attempt.
    pub fn designate_finisher(&self, outcome_id: Uuid, assignment: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            anyhow::ensure!(
                !state
                    .chains
                    .iter()
                    .any(|chain| chain.request.outcome_id == outcome_id && chain.finisher_reserved),
                "outcome has a reserved chain finisher"
            );
            if let Some(task) = state.outcomes.iter_mut().find(|task| task.id == outcome_id) {
                task.finishing_assignment = Some(assignment);
                task.completion_conflict = None;
            }
            Ok(())
        })
    }

    /// Whether an admitted ticket may start now under task readiness —
    /// a finishing assignment waits for siblings to settle and handoff
    /// decisions to land; an ordinary one waits for its prerequisites'
    /// accepted successes. A held
    /// assignment keeps its queued state; the next settle or decision
    /// re-evaluates.
    pub fn assignment_ready(&self, employee: &BossEmployee) -> bool {
        let Some(assignment) = &employee.assignment else {
            return true;
        };
        let state = self.state.lock();
        let Some(task) = state
            .outcomes
            .iter()
            .find(|task| task.id == assignment.outcome_id)
        else {
            return true;
        };
        if task.terminal() {
            return false;
        }
        if assignment.finishes_outcome {
            // Settled failures must not prevent the finisher from starting
            // repair work. Accepting its eventual success still uses the
            // stricter completion check, including unresolved failures.
            return task.pending_handoffs().next().is_none()
                && state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .all(|sibling| {
                        sibling.session_id == employee.session_id
                            || sibling
                                .assignment
                                .as_ref()
                                .is_none_or(|assignment| assignment.outcome_id != task.id)
                            || sibling.expired()
                            || sibling.cancelled
                    });
        }
        assignment.prerequisites.iter().all(|prerequisite| {
            state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|sibling| sibling.session_id == *prerequisite)
                .is_some_and(BossOutcome::assignment_succeeded)
        })
    }

    /// Apply outcome bookkeeping inside the employee's expiry transaction.
    pub(super) fn finish_assignment(
        state: &mut BossState,
        employee: &BossEmployee,
        now: u64,
    ) -> AssignmentFinish {
        let Some(assignment) = &employee.assignment else {
            return AssignmentFinish::Quiet;
        };
        let Some(task) = state
            .outcomes
            .iter_mut()
            .find(|task| task.id == assignment.outcome_id)
        else {
            return AssignmentFinish::Quiet;
        };
        task.last_activity_at = now;
        let succeeded = employee.expired()
            && !employee.cancelled
            && employee.blocker.is_none()
            && employee
                .expiry
                .as_ref()
                .is_some_and(|expiry| expiry.cause == ExpiryCause::Finished);
        if !succeeded || task.terminal() {
            return AssignmentFinish::Quiet;
        }
        if assignment.delivery == Some(AssistantDelivery::ReportOnly) {
            return AssignmentFinish::Reported;
        }
        let attempt = employee
            .ticket
            .as_ref()
            .map(|ticket| ticket.generation)
            .unwrap_or(0);
        if !assignment.finishes_outcome {
            if task.handoffs.iter().any(|handoff| {
                handoff.assignment == employee.session_id && handoff.attempt == attempt
            }) {
                return AssignmentFinish::Quiet;
            }
            let id = Uuid::new_v4();
            task.handoffs.push(OutcomeHandoff {
                id,
                assignment: employee.session_id,
                attempt,
                intent: assignment.after_success.clone(),
                created_at: now,
                resolution: None,
            });
            return AssignmentFinish::Handoff {
                id,
                intent: assignment.after_success.clone(),
            };
        }
        if task.finishing_assignment != Some(employee.session_id) {
            return AssignmentFinish::Quiet;
        }
        let outstanding = task.completion_outstanding(
            &state.employees,
            &state.retired_employees,
            employee.session_id,
        );
        if outstanding.is_empty() {
            task.state = OutcomeState::Completed;
            task.completed_at = Some(now);
            task.completion_conflict = None;
            task.evidence = Some(format!(
                "Finishing assignment {} ({}) finished with the task's criteria met.",
                employee.identity.name, employee.session_id
            ));
            task.history.push(OutcomeTransition {
                state: OutcomeState::Completed,
                at: now,
                actor: PlanActor::Boss,
            });
            return AssignmentFinish::Completed;
        }
        let reason = outstanding.join("; ");
        task.completion_conflict = Some(CompletionConflict {
            assignment: employee.session_id,
            attempt,
            reason: reason.clone(),
            at: now,
        });
        AssignmentFinish::Conflict { reason }
    }

    /// The reminder scan's eligibility maintenance: refresh every task's
    /// `unattended_since` — set when the task first enters an eligible
    /// stretch, cleared when it leaves — then return the tasks whose
    /// reminder is due for delivery. Callers deliver and then call
    /// [`BossService::mark_outcomes_reminded`] once per period.
    pub fn scan_outcome_reminders(&self, now: u64) -> anyhow::Result<Vec<Uuid>> {
        let mut due = Vec::new();
        self.update(|state| {
            for task in state.outcomes.iter_mut() {
                let eligible = task.reminder_eligible(&state.employees, &state.chains, now);
                match (eligible, task.unattended_since) {
                    (true, None) => task.unattended_since = Some(now),
                    (false, Some(_)) => task.unattended_since = None,
                    _ => {}
                }
                if eligible && task.reminder_due(now) {
                    due.push(task.id);
                } else if eligible
                    && let Some(reminder) = &mut task.last_reminder
                    && Some(reminder.unattended_since) == task.unattended_since
                    && reminder.escalated_at.is_none()
                    && now.saturating_sub(reminder.at.max(task.last_activity_at))
                        >= waku_protocol::boss::OUTCOME_ESCALATION_DELAY
                {
                    reminder.escalated_at = Some(now);
                }
            }
            Ok(())
        })?;
        Ok(due)
    }

    /// Mark the current period after durable enqueue, even if launch failed.
    pub fn mark_outcomes_reminded(&self, tasks: &[Uuid], now: u64) -> anyhow::Result<()> {
        self.update(|state| {
            for id in tasks {
                if let Some(task) = state.outcomes.iter_mut().find(|task| task.id == *id)
                    && let Some(unattended_since) = task.unattended_since
                {
                    task.last_reminder = Some(OutcomeReminder {
                        unattended_since,
                        at: now,
                        escalated_at: None,
                    });
                }
            }
            Ok(())
        })
    }
}

/// A still-queued ticket assigned to `outcome` — the only linked work a
/// terminal task strands, since admission readiness gates dispatch on the
/// task staying open. `queued` records without tickets are legacy working
/// rows, and running siblings settle on their own.
fn linked_queued_ticket(employee: &BossEmployee, outcome: Uuid) -> bool {
    !employee.expired()
        && !employee.cancelled
        && employee.lifecycle() == EmployeeLifecycle::Queued
        && employee.ticket.is_some()
        && employee
            .assignment
            .as_ref()
            .is_some_and(|assignment| assignment.outcome_id == outcome)
}

/// The verdict a settle's recorded facts yield — a supervisor stop is
/// cancelled, a flagged blocker or a reporting settle cause is failed,
/// and anything else finished. Shared by the settle write and the
/// load-time recovery so a row classifies the same way the roster
/// record would have.
fn assignment_verdict(
    cause: Option<ExpiryCause>,
    cancelled: bool,
    blocked: bool,
) -> AssignmentVerdict {
    if cancelled || cause == Some(ExpiryCause::Stopped) {
        AssignmentVerdict::Cancelled
    } else if blocked || cause.is_some_and(|cause| cause.reports()) {
        AssignmentVerdict::Failed
    } else {
        AssignmentVerdict::Finished
    }
}

/// The settle record a roster entry carries — `None` while it is live.
fn recorded_settle(employee: &BossEmployee) -> Option<AssignmentSettle> {
    employee.expired().then(|| AssignmentSettle {
        verdict: assignment_verdict(
            employee.expiry.as_ref().map(|expiry| expiry.cause),
            employee.cancelled,
            employee.blocker.is_some(),
        ),
        cause: employee.expiry.as_ref().map(|expiry| expiry.cause),
        blocked: employee.blocker.is_some(),
        at: employee.expired_at,
    })
}

fn follow_up_intent(assignment: &Assignment) -> Option<String> {
    (!assignment.finishes_outcome && assignment.delivery != Some(AssistantDelivery::ReportOnly))
        .then(|| assignment.after_success.clone())
}

/// Append or refresh the outcome's durable row for an admission — a
/// summon enqueue, a requeue's fresh generation, and the legacy roster
/// push all record here so the row lands in the same durable write as
/// the roster record. A row already standing for the attempt gets its
/// live fields refreshed; a recorded settle is never rewritten.
pub(super) fn record_assignment_admission(
    state: &mut BossState,
    employee: &BossEmployee,
    now: u64,
) {
    let Some(assignment) = &employee.assignment else {
        return;
    };
    let generation = employee
        .ticket
        .as_ref()
        .map(|ticket| ticket.generation)
        .unwrap_or(0);
    let Some(task) = state
        .outcomes
        .iter_mut()
        .find(|task| task.id == assignment.outcome_id)
    else {
        return;
    };
    // Inline newOutcome summons create the outcome and its first assignment
    // together. Keep that coordinator even if another takes over later.
    if task.reminder_coordinator.is_none() && task.assignments.is_empty() {
        let supervisor = employee.supervisor_id;
        task.reminder_coordinator = state
            .chat_requests
            .iter()
            .rev()
            .find(|request| {
                request.coordinator_session == Some(supervisor)
                    || request.employees.contains(&supervisor)
            })
            .and_then(|request| request.coordinator_session);
    }
    let row = OutcomeAssignment {
        session: employee.session_id,
        generation,
        identity: Some(employee.identity.clone()),
        job_title: Some(employee.job_title.clone()),
        finishes_outcome: Some(assignment.finishes_outcome),
        after_success: follow_up_intent(assignment),
        prerequisites: assignment.prerequisites.clone(),
        // The admission's own entry time — `queued_at` is the current
        // generation's queued-stint start; `created_at` is the original
        // summon's and would misdate a retry.
        assigned_at: employee.queued_at.or(Some(now)),
        settled: recorded_settle(employee),
    };
    match task
        .assignments
        .iter_mut()
        .find(|entry| entry.session == row.session && entry.generation == row.generation)
    {
        Some(existing) => {
            existing.identity = row.identity;
            existing.job_title = row.job_title;
            existing.finishes_outcome = row.finishes_outcome;
            existing.after_success = row.after_success;
            existing.prerequisites = row.prerequisites;
            existing.assigned_at = existing.assigned_at.or(row.assigned_at);
            if existing.settled.is_none() {
                existing.settled = row.settled;
            }
        }
        None => task.assignments.push(row),
    }
}

/// Resolve the admission's row in the same durable write that expires
/// the roster record. A settle landing without a row — a record written
/// before rows existed — appends the resolved row outright so the
/// outcome still names the attempt.
pub(super) fn record_assignment_settle(state: &mut BossState, employee: &BossEmployee, now: u64) {
    let Some(assignment) = &employee.assignment else {
        return;
    };
    let generation = employee
        .ticket
        .as_ref()
        .map(|ticket| ticket.generation)
        .unwrap_or(0);
    let Some(task) = state
        .outcomes
        .iter_mut()
        .find(|task| task.id == assignment.outcome_id)
    else {
        return;
    };
    let settle = AssignmentSettle {
        verdict: assignment_verdict(
            employee.expiry.as_ref().map(|expiry| expiry.cause),
            employee.cancelled,
            employee.blocker.is_some(),
        ),
        cause: employee.expiry.as_ref().map(|expiry| expiry.cause),
        blocked: employee.blocker.is_some(),
        at: employee.expired_at.or(Some(now)),
    };
    match task
        .assignments
        .iter_mut()
        .find(|entry| entry.session == employee.session_id && entry.generation == generation)
    {
        Some(row) => row.settled = Some(settle),
        None => task.assignments.push(OutcomeAssignment {
            session: employee.session_id,
            generation,
            identity: Some(employee.identity.clone()),
            job_title: Some(employee.job_title.clone()),
            finishes_outcome: Some(assignment.finishes_outcome),
            after_success: follow_up_intent(assignment),
            prerequisites: assignment.prerequisites.clone(),
            // `created_at` dates the original summon — only the first
            // generation may claim it; later admissions keep `queued_at`
            // or stay undated.
            assigned_at: employee
                .queued_at
                .or_else(|| employee.created_at.filter(|_| generation <= 1)),
            settled: Some(settle),
        }),
    }
}

/// Mark the row a live requeue leaves behind — the replaced generation
/// never settles; the fresh admission supersedes it. Rows that already
/// settled — an expired record's last admission — stand untouched.
pub(super) fn record_assignment_superseded(
    state: &mut BossState,
    employee: &BossEmployee,
    generation: u64,
    now: u64,
) {
    let Some(assignment) = &employee.assignment else {
        return;
    };
    let Some(row) = state
        .outcomes
        .iter_mut()
        .find(|task| task.id == assignment.outcome_id)
        .and_then(|task| {
            task.assignments.iter_mut().find(|entry| {
                entry.session == employee.session_id && entry.generation == generation
            })
        })
    else {
        return;
    };
    if row.settled.is_none() {
        row.settled = Some(AssignmentSettle {
            verdict: AssignmentVerdict::Superseded,
            cause: None,
            blocked: false,
            at: Some(now),
        });
    }
}

/// Reviving an employee in place re-opens the attempt its row recorded —
/// clear the settle so the row reads in flight again and the next expiry
/// records the outcome afresh.
pub(super) fn record_assignment_reopened(state: &mut BossState, employee: &BossEmployee) {
    let Some(assignment) = &employee.assignment else {
        return;
    };
    let generation = employee
        .ticket
        .as_ref()
        .map(|ticket| ticket.generation)
        .unwrap_or(0);
    if let Some(row) = state
        .outcomes
        .iter_mut()
        .find(|task| task.id == assignment.outcome_id)
        .and_then(|task| {
            task.assignments.iter_mut().find(|entry| {
                entry.session == employee.session_id && entry.generation == generation
            })
        })
    {
        row.settled = None;
    }
}

/// Load-time recovery for outcomes written before assignment rows
/// existed — the same role [`reconcile_waves`] plays for wave tallies.
/// Rebuilds each outcome's rows from the evidence that survives: every
/// linked roster record — live or retired — fills a complete row, gaps
/// in its generation count become `Unavailable` rows (the counter
/// proves the attempts existed), and references the outcome already
/// held — handoffs, a completion conflict, the finishing designation,
/// sibling prerequisites — yield sparse rows for assignments whose
/// records are gone. Missing fields stay missing: an unrecovered name,
/// job, or date is never invented. The pass is idempotent — the rows it
/// appends cover the same evidence on the next load.
pub(super) fn reconcile_outcome_assignments(state: &mut BossState) {
    // Snapshot the linked roster once so the per-outcome pass can borrow
    // the assignments list mutably.
    let linked: Vec<BossEmployee> = state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .filter(|entry| entry.assignment.is_some())
        .cloned()
        .collect();
    for task in &mut state.outcomes {
        // References the record itself carries: handoffs prove an
        // ordinary assignment's accepted success — its attempt, settle
        // time, and captured intent — and a completion conflict proves
        // the finisher's. Each yields a row keyed to its attempt.
        let mut refs: std::collections::BTreeMap<(Uuid, u64), OutcomeAssignment> =
            std::collections::BTreeMap::new();
        for handoff in &task.handoffs {
            refs.entry((handoff.assignment, handoff.attempt))
                .or_insert_with(|| OutcomeAssignment {
                    session: handoff.assignment,
                    generation: handoff.attempt,
                    identity: None,
                    job_title: None,
                    finishes_outcome: Some(false),
                    after_success: Some(handoff.intent.clone()),
                    prerequisites: Vec::new(),
                    assigned_at: None,
                    settled: Some(AssignmentSettle {
                        verdict: AssignmentVerdict::Finished,
                        cause: None,
                        blocked: false,
                        at: Some(handoff.created_at),
                    }),
                });
        }
        if let Some(conflict) = &task.completion_conflict {
            refs.entry((conflict.assignment, conflict.attempt))
                .or_insert_with(|| OutcomeAssignment {
                    session: conflict.assignment,
                    generation: conflict.attempt,
                    identity: None,
                    job_title: None,
                    finishes_outcome: Some(true),
                    after_success: None,
                    prerequisites: Vec::new(),
                    assigned_at: None,
                    settled: Some(AssignmentSettle {
                        verdict: AssignmentVerdict::Finished,
                        cause: None,
                        blocked: false,
                        at: Some(conflict.at),
                    }),
                });
        }
        // Session-level references — the finishing designation and the
        // sibling prerequisites a linked employee still names — prove an
        // assignment existed but not which generation ran it.
        let mut ref_sessions: Vec<(Uuid, Option<bool>)> = Vec::new();
        if let Some(finisher) = task.finishing_assignment {
            ref_sessions.push((finisher, Some(true)));
        }
        let roster: Vec<&BossEmployee> = linked
            .iter()
            .filter(|entry| {
                entry
                    .assignment
                    .as_ref()
                    .is_some_and(|assignment| assignment.outcome_id == task.id)
            })
            .collect();
        for employee in &roster {
            for prerequisite in &employee.assignment.as_ref().unwrap().prerequisites {
                ref_sessions.push((*prerequisite, None));
            }
        }
        // Pending rows carry a sort key — the known admission or settle
        // time, else the end — so recovered history lands in
        // deterministic chronological order: an employee's earlier
        // generations always precede its latest.
        let mut pending: Vec<(u64, Uuid, u64, OutcomeAssignment)> = Vec::new();
        let covered = |assignments: &[OutcomeAssignment],
                       pending: &[(u64, Uuid, u64, OutcomeAssignment)],
                       session: Uuid,
                       generation: u64| {
            assignments
                .iter()
                .chain(pending.iter().map(|(.., row)| row))
                .any(|row| row.session == session && row.generation == generation)
        };
        let mut roster_sorted = roster;
        roster_sorted.sort_by_key(|entry| (entry.created_at.unwrap_or(u64::MAX), entry.session_id));
        for employee in roster_sorted {
            let assignment = employee.assignment.as_ref().unwrap();
            let session = employee.session_id;
            let generation = employee
                .ticket
                .as_ref()
                .map(|ticket| ticket.generation)
                .unwrap_or(0);
            let key = employee.created_at.unwrap_or(u64::MAX);
            // Every generation before the ticket's current one provably
            // ended — the admission count survives even when the results
            // do not. Recorded interruptions pair with those generations
            // in order, but only when the count matches exactly: a
            // settle that never counted as an interruption would skew
            // the pairing, so partial evidence stays unassigned.
            let interruptions = employee
                .ticket
                .as_ref()
                .map(|ticket| ticket.interruptions.as_slice())
                .unwrap_or_default();
            let pairable = interruptions.len() as u64 == generation.saturating_sub(1);
            for prior in 1..generation {
                if covered(&task.assignments, &pending, session, prior) {
                    continue;
                }
                let row = if let Some(row) = refs.remove(&(session, prior)) {
                    row
                } else {
                    let settle = if pairable {
                        let record = &interruptions[(prior - 1) as usize];
                        AssignmentSettle {
                            verdict: assignment_verdict(Some(record.cause), false, false),
                            cause: Some(record.cause),
                            blocked: false,
                            at: Some(record.at),
                        }
                    } else {
                        AssignmentSettle {
                            verdict: AssignmentVerdict::Unavailable,
                            cause: None,
                            blocked: false,
                            at: None,
                        }
                    };
                    // The admission's own fields are fixed at summon, so
                    // the surviving record still speaks for them — only
                    // the attempt's own timing and result are lost.
                    OutcomeAssignment {
                        session,
                        generation: prior,
                        identity: Some(employee.identity.clone()),
                        job_title: Some(employee.job_title.clone()),
                        finishes_outcome: Some(assignment.finishes_outcome),
                        after_success: follow_up_intent(assignment),
                        prerequisites: assignment.prerequisites.clone(),
                        assigned_at: None,
                        settled: Some(settle),
                    }
                };
                pending.push((key, session, prior, row));
            }
            // The current generation's row — a fresh append, or a fill
            // of whatever a sparse recovered row still lacks.
            if let Some(row) = task
                .assignments
                .iter_mut()
                .find(|entry| entry.session == session && entry.generation == generation)
            {
                if row.identity.is_none() {
                    row.identity = Some(employee.identity.clone());
                }
                if row.job_title.is_none() {
                    row.job_title = Some(employee.job_title.clone());
                }
                if row.finishes_outcome.is_none() {
                    row.finishes_outcome = Some(assignment.finishes_outcome);
                }
                if row.after_success.is_none() {
                    row.after_success = follow_up_intent(assignment);
                }
                if row.prerequisites.is_empty() {
                    row.prerequisites = assignment.prerequisites.clone();
                }
                if row.assigned_at.is_none() {
                    // Same dating rule as the admission write: only a
                    // first generation may claim the summon time.
                    row.assigned_at = employee
                        .queued_at
                        .or_else(|| employee.created_at.filter(|_| generation <= 1));
                }
                if row.settled.is_none() {
                    row.settled = recorded_settle(employee);
                }
            } else {
                pending.push((
                    key,
                    session,
                    generation,
                    OutcomeAssignment {
                        session,
                        generation,
                        identity: Some(employee.identity.clone()),
                        job_title: Some(employee.job_title.clone()),
                        finishes_outcome: Some(assignment.finishes_outcome),
                        after_success: follow_up_intent(assignment),
                        prerequisites: assignment.prerequisites.clone(),
                        assigned_at: employee
                            .queued_at
                            .or_else(|| employee.created_at.filter(|_| generation <= 1)),
                        settled: recorded_settle(employee),
                    },
                ));
            }
        }
        // Attempt-level references no roster row covered — the record is
        // gone; the sparse row is the honest remainder.
        for ((session, attempt), row) in refs {
            if covered(&task.assignments, &pending, session, attempt) {
                continue;
            }
            let key = row.settled.as_ref().and_then(|settle| settle.at);
            pending.push((key.unwrap_or(u64::MAX), session, attempt, row));
        }
        // Session-level references prove only that the assignment
        // existed — generation, timing, and result are all unavailable.
        for (session, finishes_outcome) in ref_sessions {
            let known = task
                .assignments
                .iter()
                .chain(pending.iter().map(|(.., row)| row))
                .any(|row| row.session == session);
            if known {
                continue;
            }
            pending.push((
                u64::MAX,
                session,
                0,
                OutcomeAssignment {
                    session,
                    generation: 0,
                    identity: None,
                    job_title: None,
                    finishes_outcome,
                    after_success: None,
                    prerequisites: Vec::new(),
                    assigned_at: None,
                    settled: Some(AssignmentSettle {
                        verdict: AssignmentVerdict::Unavailable,
                        cause: None,
                        blocked: false,
                        at: None,
                    }),
                },
            ));
        }
        pending.sort_by_key(|(key, session, generation, _)| (*key, *session, *generation));
        task.assignments
            .extend(pending.into_iter().map(|(.., row)| row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::fs;
    use waku_protocol::boss::EmployeeExpiry;
    use waku_protocol::boss::EmployeeGoal;
    use waku_protocol::boss::InterruptionRecord;

    use super::super::test_support::{admit, outcome_fixture, test_ticket};

    #[test]
    fn employee_purpose_persists_without_inventing_legacy_intent() {
        use waku_protocol::boss::EmployeePurpose;
        let root = std::env::temp_dir().join(format!("purpose-persistence-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let employee = admit(&service, boss, "Build the app", None);
        assert_eq!(employee.purpose, None);
        let legacy: BossEmployee =
            serde_json::from_value(serde_json::to_value(&employee).unwrap()).unwrap();
        assert_eq!(legacy.purpose, None);
        assert_eq!(
            legacy.assignment_kind,
            waku_protocol::boss::PlanAssignmentKind::Implementation
        );
        service
            .set_employee_purpose(employee.session_id, EmployeePurpose::Helping)
            .unwrap();
        let mut expected = serde_json::to_value(employee).unwrap();
        expected["purpose"] = serde_json::json!("helping");
        // This legacy fixture predates admission numbers. Opening assigns
        // its first stable handle without changing the recorded purpose.
        expected["number"] = serde_json::json!(1);
        drop(service);
        let reopened = BossService::open(root.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(reopened.employee(legacy.session_id).unwrap()).unwrap(),
            expected
        );
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    fn admit_on(
        service: &BossService,
        boss: Uuid,
        outcome: Uuid,
        finishes: bool,
        intent: Option<&str>,
    ) -> BossEmployee {
        let assignment = service
            .assignment_admission(
                Some(outcome),
                None,
                finishes,
                intent.map(str::to_owned),
                Vec::new(),
                None,
            )
            .unwrap()
            .unwrap();
        let employee = admit(service, boss, "Assignment", Some(assignment));
        if finishes {
            service
                .designate_finisher(outcome, employee.session_id)
                .unwrap();
        }
        employee
    }

    fn settle_ok(service: &BossService, session: Uuid) -> AssignmentFinish {
        service
            .begin_finishing(session, false, false, ExpiryCause::Finished)
            .unwrap();
        service.complete_expiry(session, None).unwrap().assignment
    }

    #[test]
    fn expiry_publishes_assignment_completion_atomically() {
        for finishes in [false, true] {
            let root = std::env::temp_dir().join(format!("boss-atomic-finish-{}", Uuid::new_v4()));
            let (service, boss) = outcome_fixture(&root);
            let task = service
                .create_outcome(None, "Ship the repair", "Checks pass")
                .unwrap();
            let employee = admit_on(&service, boss, task.id, finishes, None);
            service
                .begin_finishing(employee.session_id, false, false, ExpiryCause::Finished)
                .unwrap();
            let snapshots = std::sync::Arc::new(Mutex::new(Vec::<BossState>::new()));
            let saved = snapshots.clone();
            let path = root.join("boss.json");
            service.set_task_notifier(std::sync::Arc::new(move || {
                saved
                    .lock()
                    .push(serde_json::from_slice(&fs::read(&path).unwrap()).unwrap());
            }));
            service.complete_expiry(employee.session_id, None).unwrap();
            assert_eq!(snapshots.lock().len(), 1);
            let snapshot = snapshots.lock().pop().unwrap();
            assert!(snapshot.employees[0].expired());
            let task = &snapshot.outcomes[0];
            if finishes {
                assert_eq!(
                    task.state,
                    OutcomeState::Completed,
                    "expiry must publish the completed outcome in the same write"
                );
            } else {
                assert_eq!(
                    task.handoffs.len(),
                    1,
                    "expiry must publish the pending handoff in the same write"
                );
                assert_eq!(task.handoffs[0].assignment, employee.session_id);
            }
            let reopened = BossService::open(root.clone()).unwrap();
            assert_eq!(reopened.document().outcomes[0].state, task.state);
            assert_eq!(
                reopened.document().outcomes[0].handoffs.len(),
                task.handoffs.len()
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    fn outcome(service: &BossService, id: Uuid) -> BossOutcome {
        service
            .document()
            .outcomes
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .unwrap()
    }

    /// An outcome opens with no assignments and stays open until an
    /// explicit completion — zero assignments never infers success, and
    /// the record survives a service reopen.
    #[test]
    fn an_outcome_opens_empty_and_closes_only_on_explicit_evidence() {
        let root = std::env::temp_dir().join(format!("boss-outcome-empty-{}", Uuid::new_v4()));
        let (service, _boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(
                None,
                "Make transfers fail cleanly",
                "every failure names a cause",
            )
            .unwrap();
        assert_eq!(task.state, OutcomeState::Open);
        assert!(task.handoffs.is_empty());
        // Completion is an explicit act: evidence is required.
        assert!(
            service
                .set_outcome_state(None, task.id, OutcomeState::Completed, None)
                .is_err()
        );
        assert_eq!(outcome(&service, task.id).state, OutcomeState::Open);
        let (closed, stop) = service
            .set_outcome_state(
                None,
                task.id,
                OutcomeState::Completed,
                Some("verified in the QA app".into()),
            )
            .unwrap();
        assert_eq!(closed.state, OutcomeState::Completed);
        assert!(stop.is_empty());
        assert_eq!(closed.evidence.as_deref(), Some("verified in the QA app"));
        drop(service);
        let reopened = BossService::open(root.clone()).unwrap();
        assert_eq!(
            outcome(&reopened, task.id).state,
            OutcomeState::Completed,
            "the durable record outlives the service that wrote it"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn report_only_assignment_preserves_its_delivery_across_restart() {
        use waku_protocol::boss_chat::{Prompt, RequestStatus, Routing};

        let root = std::env::temp_dir().join(format!("boss-report-only-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Ship the update", "Tests pass")
            .unwrap();
        let request = Uuid::new_v4();
        service
            .seed_chat_request(
                Prompt {
                    id: request,
                    text: "Promote the update".into(),
                    submitted_at: 1,
                    project_id: None,
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Pending,
                },
                boss,
            )
            .unwrap();
        let employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Promote the update".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        let project = Uuid::new_v4();
        let admit = |finishes, intent| {
            let mut ticket = test_ticket(Some(task.id));
            ticket.local_write_approved = Some(false);
            service.enqueue_assignment_with(
                employee.clone(),
                ticket,
                None,
                finishes,
                intent,
                Vec::new(),
                Some(AssistantDelivery::ReportOnly),
                Some(request),
                Some(project),
                None,
            )
        };
        assert!(
            admit(true, None)
                .unwrap_err()
                .to_string()
                .contains("finishesOutcome")
        );
        assert!(
            admit(false, Some("Review".into()))
                .unwrap_err()
                .to_string()
                .contains("afterSuccess")
        );
        assert_eq!(service.document().chat_requests[0].project_id, None);
        let admitted = admit(false, None).unwrap();
        assert_eq!(service.document().chat_requests[0].project_id, Some(project));
        assert_eq!(service.chat_coordinator_status(boss), Some(RequestStatus::Blocked));
        service.set_chat_request_project(boss, Uuid::new_v4()).unwrap();
        assert_eq!(service.document().chat_requests[0].project_id, Some(project));
        drop(service);
        let reopened = BossService::open(root.clone()).unwrap();
        reopened.reserve_outstanding_chat_handoffs().unwrap();
        assert_eq!(reopened.document().chat_requests[0].project_id, Some(project));
        assert_eq!(reopened.chat_coordinator_status(boss), Some(RequestStatus::Blocked));
        reopened.update_employee_ticket(admitted.session_id, |ticket| {
            ticket.local_write_approved = Some(true);
        }).unwrap();
        assert_eq!(reopened.chat_coordinator_status(boss), Some(RequestStatus::Active));
        assert_eq!(
            settle_ok(&reopened, admitted.session_id),
            AssignmentFinish::Reported
        );
        let task = outcome(&reopened, task.id);
        assert_eq!(task.state, OutcomeState::Open);
        assert!(task.handoffs.is_empty());
        assert_eq!(task.assignments.len(), 1);
        assert!(task.assignments[0].after_success.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    /// An ordinary success writes exactly one durable handoff carrying
    /// the authored intent — the same attempt can never write two, and
    /// the record survives a daemon restart.
    #[test]
    fn an_ordinary_success_leaves_one_durable_handoff() {
        let root = std::env::temp_dir().join(format!("boss-outcome-handoff-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "")
            .unwrap();
        let employee = admit_on(
            &service,
            boss,
            task.id,
            false,
            Some("Use the diagnosis to assign the repair"),
        );
        let finish = settle_ok(&service, employee.session_id);
        let AssignmentFinish::Handoff { id, intent } = finish else {
            panic!("expected a handoff, got {finish:?}")
        };
        assert_eq!(intent, "Use the diagnosis to assign the repair");
        let handoff = outcome(&service, task.id)
            .handoffs
            .into_iter()
            .find(|handoff| handoff.id == id)
            .unwrap();
        assert!(handoff.pending());
        assert_eq!(handoff.intent, intent);
        // A re-driven finish for the same attempt writes no second handoff.
        let again = service
            .complete_expiry(employee.session_id, None)
            .unwrap()
            .assignment;
        assert_eq!(again, AssignmentFinish::Quiet);
        assert_eq!(outcome(&service, task.id).handoffs.len(), 1);
        drop(service);
        let reopened = BossService::open(root.clone()).unwrap();
        let stored = outcome(&reopened, task.id);
        assert_eq!(stored.handoffs.len(), 1, "the handoff survives rotation");
        assert!(stored.handoffs[0].pending());
        fs::remove_dir_all(root).unwrap();
    }

    /// The designated finishing assignment completes its outcome without
    /// a handoff, a report, or any other notice — the transition and
    /// evidence land on the durable record alone.
    #[test]
    fn a_finishing_success_completes_silently() {
        let root = std::env::temp_dir().join(format!("boss-outcome-finish-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(
                None,
                "Make transfers fail cleanly",
                "every failure names a cause",
            )
            .unwrap();
        // Intent on a finisher is a conflict the admission must refuse.
        assert!(
            service
                .assignment_admission(
                    Some(task.id),
                    None,
                    true,
                    Some("tell the boss".into()),
                    Vec::new(),
                    None,
                )
                .is_err()
        );
        let employee = admit_on(&service, boss, task.id, true, None);
        let finish = settle_ok(&service, employee.session_id);
        assert_eq!(finish, AssignmentFinish::Completed);
        let task = outcome(&service, task.id);
        assert_eq!(task.state, OutcomeState::Completed);
        assert!(task.completed_at.is_some());
        assert!(task.evidence.is_some());
        assert!(task.handoffs.is_empty(), "a finisher leaves no handoff");
        assert!(task.completion_conflict.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    /// The finisher cannot dispatch while work or decisions are
    /// outstanding, and a success that lands anyway — the completion
    /// conditions failed at acceptance — records a conflict rather than
    /// a transition.
    #[test]
    fn a_finisher_waits_then_conflicts_on_outstanding_work() {
        let root = std::env::temp_dir().join(format!("boss-outcome-conflict-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(
                None,
                "Make transfers fail cleanly",
                "every failure names a cause",
            )
            .unwrap();
        let worker = admit_on(&service, boss, task.id, false, None);
        let finisher = admit_on(&service, boss, task.id, true, None);
        assert!(
            !service.assignment_ready(&finisher),
            "a live sibling holds the finisher"
        );
        // Finish the sibling but leave its handoff pending — the decision
        // is still outstanding work.
        let AssignmentFinish::Handoff { id, .. } = settle_ok(&service, worker.session_id) else {
            panic!("expected a handoff")
        };
        assert!(
            !service.assignment_ready(&finisher),
            "a pending handoff holds the finisher"
        );
        // A success landing while unmet records the conflict, not a close.
        let finish = settle_ok(&service, finisher.session_id);
        let AssignmentFinish::Conflict { reason } = finish else {
            panic!("expected a conflict, got {finish:?}")
        };
        assert!(reason.contains("handoff"), "{reason}");
        let task = outcome(&service, task.id);
        assert_eq!(task.state, OutcomeState::Open);
        assert!(task.completion_conflict.is_some());
        // A fresh designation supersedes the conflict; the handoff can
        // still be resolved and the outcome completed explicitly.
        service
            .resolve_handoff(
                None,
                task.id,
                id,
                waku_protocol::boss::HandoffDecision::Dismiss,
            )
            .unwrap();
        assert_eq!(outcome(&service, task.id).pending_handoffs().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_finisher_can_start_after_failed_siblings_settle_but_cannot_close_the_outcome() {
        let root = std::env::temp_dir().join(format!("boss-finisher-repair-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Repair failed work", "verified repair")
            .unwrap();
        let worker = admit_on(&service, boss, task.id, false, None);
        let finisher = admit_on(&service, boss, task.id, true, None);
        assert!(!service.assignment_ready(&finisher));
        service
            .set_employee_blocker(worker.session_id, "launch failed".into())
            .unwrap();
        service
            .begin_finishing(worker.session_id, false, false, ExpiryCause::Failed)
            .unwrap();
        service.complete_expiry(worker.session_id, None).unwrap();
        assert!(
            outcome(&service, task.id)
                .pending_handoffs()
                .next()
                .is_none()
        );
        assert!(
            service.assignment_ready(&finisher),
            "a settled failure permits repair work"
        );
        // Recovery must make the same admission decision from the durable record.
        drop(service);
        let service = BossService::open(root.clone()).unwrap();
        assert!(service.assignment_ready(&finisher));
        assert!(matches!(
            settle_ok(&service, finisher.session_id),
            AssignmentFinish::Conflict { .. }
        ));
        assert_eq!(outcome(&service, task.id).state, OutcomeState::Open);
        drop(service);
        fs::remove_dir_all(root).unwrap();
    }

    /// One live finisher per outcome: a second designation is refused at
    /// admission, a cancelled finisher hands the designation back, and a
    /// stale attempt that finishes anyway cannot move the outcome.
    #[test]
    fn the_finishing_designation_is_exclusive_and_recoverable() {
        let root = std::env::temp_dir().join(format!("boss-outcome-finisher-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        let finisher = admit_on(&service, boss, task.id, true, None);
        // While the designation is live, a second finisher and any new
        // ordinary work are both refused — the finishing phase holds its
        // completion contract stable.
        assert!(
            service
                .assignment_admission(Some(task.id), None, true, None, Vec::new(), None)
                .is_err()
        );
        assert!(
            service
                .assignment_admission(Some(task.id), None, false, None, Vec::new(), None)
                .is_err()
        );
        // Cancelling the finisher clears the designation; the outcome
        // stays open until a replacement or an explicit completion.
        service.mark_cancelled(finisher.session_id).unwrap();
        let task = outcome(&service, task.id);
        assert!(task.finishing_assignment.is_none());
        assert_eq!(task.state, OutcomeState::Open);
        // The cancelled attempt's own settle cannot revive the flag.
        service
            .begin_finishing(finisher.session_id, false, true, ExpiryCause::Stopped)
            .unwrap();
        assert_eq!(
            service
                .complete_expiry(finisher.session_id, None)
                .unwrap()
                .assignment,
            AssignmentFinish::Quiet
        );
        assert!(outcome(&service, task.id).finishing_assignment.is_none());
        // A replacement admits and completes.
        let replacement = admit_on(&service, boss, task.id, true, None);
        assert_eq!(
            settle_ok(&service, replacement.session_id),
            AssignmentFinish::Completed
        );
        assert_eq!(outcome(&service, task.id).state, OutcomeState::Completed);
        fs::remove_dir_all(root).unwrap();
    }

    /// Handoffs gate explicit completion: `completeOutcome` inside a
    /// resolution settles the record with evidence, while `setOutcomeState`
    /// refuses until every handoff is decided.
    #[test]
    fn pending_handoffs_block_completion() {
        let root = std::env::temp_dir().join(format!("boss-outcome-gate-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        let employee = admit_on(&service, boss, task.id, false, Some("verify next"));
        let AssignmentFinish::Handoff { id, .. } = settle_ok(&service, employee.session_id) else {
            panic!("expected a handoff")
        };
        assert!(
            service
                .set_outcome_state(None, task.id, OutcomeState::Completed, Some("done".into()))
                .is_err(),
            "a pending handoff blocks completion"
        );
        // The decision that accepts the result completes the outcome with
        // its evidence — a second notification would duplicate nothing.
        service
            .resolve_handoff(
                None,
                task.id,
                id,
                waku_protocol::boss::HandoffDecision::CompleteOutcome {
                    evidence: "the result already achieved the outcome".into(),
                },
            )
            .unwrap();
        let task = outcome(&service, task.id);
        assert_eq!(task.state, OutcomeState::Completed);
        assert_eq!(
            task.evidence.as_deref(),
            Some("the result already achieved the outcome")
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// Completing a task retires the tickets still queued behind it —
    /// readiness gates dispatch on the task staying open, so they could
    /// never start — while a working sibling and another task's queue
    /// stay untouched.
    #[test]
    fn completing_an_outcome_stops_only_its_queued_tickets() {
        let root = std::env::temp_dir().join(format!("boss-outcome-queue-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        let other = service
            .create_outcome(None, "Keep the queue durable", "criteria")
            .unwrap();
        let queued = admit_ticketed(&service, boss, task.id, "Follow-up once open");
        let working = admit_on(&service, boss, task.id, false, None);
        let elsewhere = admit_ticketed(&service, boss, other.id, "Unrelated ticket");
        let (closed, stop) = service
            .set_outcome_state(
                None,
                task.id,
                OutcomeState::Completed,
                Some("verified in the QA app".into()),
            )
            .unwrap();
        assert_eq!(closed.state, OutcomeState::Completed);
        assert_eq!(stop, vec![queued.session_id]);
        let sibling = service.employee(working.session_id).unwrap();
        assert!(
            !sibling.expired() && !sibling.cancelled,
            "a working sibling keeps running"
        );
        let untouched = service.employee(elsewhere.session_id).unwrap();
        assert_eq!(untouched.lifecycle(), EmployeeLifecycle::Queued);
        fs::remove_dir_all(root).unwrap();
    }

    /// A `completeOutcome` handoff decision retires the same stranded
    /// queue a direct completion reports.
    #[test]
    fn a_complete_outcome_decision_stops_its_queued_tickets() {
        let root =
            std::env::temp_dir().join(format!("boss-outcome-handoff-queue-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        let worker = admit_on(&service, boss, task.id, false, Some("verify next"));
        let queued = admit_ticketed(&service, boss, task.id, "Follow-up once open");
        let AssignmentFinish::Handoff { id, .. } = settle_ok(&service, worker.session_id) else {
            panic!("expected a handoff")
        };
        let (closed, stop) = service
            .resolve_handoff(
                None,
                task.id,
                id,
                waku_protocol::boss::HandoffDecision::CompleteOutcome {
                    evidence: "the result already achieved the outcome".into(),
                },
            )
            .unwrap();
        assert_eq!(closed.state, OutcomeState::Completed);
        assert_eq!(stop, vec![queued.session_id]);
        fs::remove_dir_all(root).unwrap();
    }

    /// `newOutcome` creates the parent atomically with its first
    /// assignment — a validation failure leaves no orphan record behind.
    #[test]
    fn a_new_outcome_summon_creates_its_parent_atomically() {
        let root = std::env::temp_dir().join(format!("boss-outcome-atomic-{}", Uuid::new_v4()));
        let (service, _boss) = outcome_fixture(&root);
        let new_outcome = |criteria: &str| NewOutcome {
            outcome: "Make transfers fail cleanly".into(),
            success_criteria: criteria.into(),
        };
        // A finisher on a criteria-less parent fails before any write.
        assert!(
            service
                .assignment_admission(None, Some(new_outcome("")), true, None, Vec::new(), None,)
                .is_err()
        );
        assert!(
            service.document().outcomes.is_empty(),
            "the rejected admission left no orphan outcome"
        );
        // outcomeId and newOutcome are mutually exclusive.
        assert!(
            service
                .assignment_admission(
                    Some(Uuid::new_v4()),
                    Some(new_outcome("criteria")),
                    false,
                    None,
                    Vec::new(),
                    None,
                )
                .is_err()
        );
        let assignment = service
            .assignment_admission(
                None,
                Some(new_outcome("every failure names a cause")),
                false,
                None,
                Vec::new(),
                None,
            )
            .unwrap()
            .unwrap();
        let task = outcome(&service, assignment.outcome_id);
        assert_eq!(task.outcome, "Make transfers fail cleanly");
        assert_eq!(task.success_criteria, "every failure names a cause");
        assert_eq!(task.state, OutcomeState::Open);
        assert_eq!(assignment.after_success, DEFAULT_AFTER_SUCCESS);
        fs::remove_dir_all(root).unwrap();
    }

    /// Prerequisites admit only sibling assignments and gate dispatch
    /// until each one's success is accepted — a late result on a
    /// cancelled outcome is history that cannot revive it.
    #[test]
    fn prerequisites_gate_work_and_terminal_outcomes_stay_closed() {
        let root = std::env::temp_dir().join(format!("boss-outcome-prereq-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        // A stranger cannot be a prerequisite.
        let stranger = admit(&service, boss, "Stranger", None);
        assert!(
            service
                .assignment_admission(
                    Some(task.id),
                    None,
                    false,
                    None,
                    vec![stranger.session_id],
                    None,
                )
                .is_err()
        );
        let worker = admit_on(&service, boss, task.id, false, None);
        let dependent = {
            let assignment = service
                .assignment_admission(
                    Some(task.id),
                    None,
                    false,
                    None,
                    vec![worker.session_id],
                    None,
                )
                .unwrap()
                .unwrap();
            admit(&service, boss, "Dependent", Some(assignment))
        };
        assert!(!service.assignment_ready(&dependent));
        settle_ok(&service, worker.session_id);
        // The prerequisite succeeded — the dependent may dispatch even
        // while the handoff is still pending.
        assert!(service.assignment_ready(&dependent));
        // Cancelling the outcome names the still-live assignment to stop,
        // and a success landing afterwards cannot revive the record.
        let (cancelled, stop) = service
            .set_outcome_state(
                None,
                task.id,
                OutcomeState::Cancelled,
                Some("replaced".into()),
            )
            .unwrap();
        assert_eq!(cancelled.state, OutcomeState::Cancelled);
        assert_eq!(stop, vec![dependent.session_id]);
        service.mark_cancelled(dependent.session_id).unwrap();
        service
            .begin_finishing(dependent.session_id, false, true, ExpiryCause::Stopped)
            .unwrap();
        assert_eq!(
            service
                .complete_expiry(dependent.session_id, None)
                .unwrap()
                .assignment,
            AssignmentFinish::Quiet
        );
        assert_eq!(outcome(&service, task.id).state, OutcomeState::Cancelled);
        fs::remove_dir_all(root).unwrap();
    }

    /// The reminder scan: eligibility requires an open outcome with no
    /// live work, pending handoff, conflict, or active wait — the grace
    /// period then delivers once and a day later the UI takes over.
    #[test]
    fn unattended_reminders_scan_mark_and_suppress() {
        let root = std::env::temp_dir().join(format!("boss-outcome-remind-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let now = waku_protocol::model::unix_time();
        let task = service
            .create_outcome(None, "Make transfers fail cleanly", "criteria")
            .unwrap();
        // The first scan starts the grace clock — nothing is due yet.
        assert!(service.scan_outcome_reminders(now).unwrap().is_empty());
        assert_eq!(outcome(&service, task.id).unattended_since, Some(now));
        assert!(
            service
                .scan_outcome_reminders(now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE - 1)
                .unwrap()
                .is_empty()
        );
        // Grace expired — the outcome makes the batch once.
        let due = service
            .scan_outcome_reminders(now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 1)
            .unwrap();
        assert_eq!(due, vec![task.id]);
        // The first reminder suppresses all repeats for this period.
        service
            .mark_outcomes_reminded(
                &due,
                now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 1,
            )
            .unwrap();
        assert!(
            service
                .scan_outcome_reminders(now + 3600)
                .unwrap()
                .is_empty()
        );
        let due = service
            .scan_outcome_reminders(
                now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE
                    + waku_protocol::boss::OUTCOME_ESCALATION_DELAY
                    + 2,
            )
            .unwrap();
        assert!(due.is_empty());
        let escalated = outcome(&service, task.id);
        assert!(escalated.unattended_attention_at().is_some());
        assert_eq!(
            escalated.attention_evidence([], &[]),
            (true, escalated.unattended_attention_at())
        );
        // A live assignment ends eligibility outright — no reminder.
        let _employee = admit_on(&service, boss, task.id, false, None);
        assert!(
            service
                .scan_outcome_reminders(
                    now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE
                        + waku_protocol::boss::OUTCOME_ESCALATION_DELAY
                        + 3,
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            outcome(&service, task.id).unattended_since,
            None,
            "live work clears the unattended stamp"
        );
        assert_eq!(outcome(&service, task.id).unattended_attention_at(), None);
        fs::remove_dir_all(root).unwrap();
    }

    /// Waits and snoozes shield an unattended outcome; a wait's expiry
    /// starts a fresh grace period, and a pending handoff keeps its own
    /// delivery channel instead of a second reminder.
    #[test]
    fn waits_snoozes_and_handoffs_suppress_reminders() {
        let root = std::env::temp_dir().join(format!("boss-outcome-waits-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let now = waku_protocol::model::unix_time();
        let task = service
            .create_outcome(None, "Review notifications", "criteria")
            .unwrap();
        service
            .set_outcome_waiting(
                None,
                task.id,
                Some(OutcomeWait::Until {
                    at: now + 7200,
                    recorded_at: None,
                }),
                None,
            )
            .unwrap();
        assert_eq!(
            outcome(&service, task.id)
                .waiting
                .as_ref()
                .and_then(OutcomeWait::recorded_at),
            Some(now),
            "the write stamps the wait's own record time"
        );
        assert!(
            service
                .scan_outcome_reminders(now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 60)
                .unwrap()
                .is_empty(),
            "a tracked wait suppresses the reminder"
        );
        // The wait lapses — the next scan re-enters eligibility fresh.
        service.scan_outcome_reminders(now + 8000).unwrap();
        assert_eq!(
            outcome(&service, task.id).unattended_since,
            Some(now + 8000)
        );
        // A snooze shields while it lasts; clearing it re-arms.
        service
            .set_outcome_waiting(None, task.id, None, Some(now + 9000))
            .unwrap();
        assert!(
            service
                .scan_outcome_reminders(now + 8500)
                .unwrap()
                .is_empty()
        );
        // A pending handoff has its own delivery channel — no reminder.
        service
            .set_outcome_waiting(None, task.id, None, None)
            .unwrap();
        let employee = admit_on(&service, boss, task.id, false, None);
        settle_ok(&service, employee.session_id);
        service.scan_outcome_reminders(now + 10_000).unwrap();
        let _ = service.scan_outcome_reminders(now + 20_000).unwrap();
        assert!(
            outcome(&service, task.id).unattended_since.is_none(),
            "a pending handoff is never 'missing coordination'"
        );
        // Completion before delivery suppresses the pending reminder.
        let other = service
            .create_outcome(None, "Repair file transfers", "criteria")
            .unwrap();
        service.scan_outcome_reminders(now + 30_000).unwrap();
        let due = service
            .scan_outcome_reminders(
                now + 30_000 + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 1,
            )
            .unwrap();
        assert!(due.contains(&other.id));
        service
            .set_outcome_state(None, other.id, OutcomeState::Completed, Some("done".into()))
            .unwrap();
        assert!(
            !service
                .scan_outcome_reminders(
                    now + 30_000 + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 2
                )
                .unwrap()
                .contains(&other.id),
            "completion suppresses the pending reminder silently"
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// The daemon's summon path in miniature — the employee carries its
    /// assignment and a ticket stamped for the outcome into the one
    /// durable admission write.
    fn admit_ticketed(
        service: &BossService,
        boss: Uuid,
        outcome_id: Uuid,
        title: &str,
    ) -> BossEmployee {
        let assignment = service
            .assignment_admission(Some(outcome_id), None, false, None, Vec::new(), None)
            .unwrap()
            .unwrap();
        let mut employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                title.into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        employee.assignment = Some(assignment);
        service
            .enqueue_ticket(employee, test_ticket(Some(outcome_id)))
            .unwrap()
    }

    /// Every admission writes a durable row on the outcome — employee,
    /// job, and settle verdict read the same after the roster record
    /// retires and the service restarts, in admission order.
    #[test]
    fn assignment_history_survives_retirement_and_restart() {
        let root = std::env::temp_dir().join(format!("boss-outcome-history-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Ship durable history", "criteria")
            .unwrap();
        let first = admit_ticketed(&service, boss, task.id, "Probe the failure");
        let second = admit_ticketed(&service, boss, task.id, "Land the fix");
        // The first attempt fails; the second finishes.
        service
            .begin_finishing(first.session_id, false, false, ExpiryCause::Failed)
            .unwrap();
        service.complete_expiry(first.session_id, None).unwrap();
        settle_ok(&service, second.session_id);

        let rows = outcome(&service, task.id).assignments;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session, first.session_id);
        assert_eq!(rows[0].generation, 1);
        assert_eq!(rows[0].job_title.as_deref(), Some("Probe the failure"));
        assert_eq!(rows[0].identity.as_ref().unwrap().name, first.identity.name);
        assert!(rows[0].assigned_at.is_some());
        assert_eq!(
            rows[0].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Failed
        );
        assert_eq!(
            rows[0].settled.as_ref().unwrap().cause,
            Some(ExpiryCause::Failed)
        );
        assert_eq!(rows[1].session, second.session_id);
        assert_eq!(
            rows[1].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Finished
        );

        // Retirement empties the roster; the rows are the outcome's own.
        service
            .update(|state| {
                for employee in &mut state.employees {
                    employee.expired_at = Some(100);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(service.retire_expired(3_700).unwrap().len(), 2);
        assert!(service.document().employees.is_empty());
        drop(service);
        let restored = BossService::open(root.clone()).unwrap();
        let rows = outcome(&restored, task.id).assignments;
        assert_eq!(
            rows.len(),
            2,
            "history outlives the roster records and the restart"
        );
        assert_eq!(rows[0].identity.as_ref().unwrap().name, first.identity.name);
        assert_eq!(rows[1].job_title.as_deref(), Some("Land the fix"));
        // Even losing every roster record cannot take the history — the
        // outcome owns the rows itself.
        restored
            .update(|state| {
                std::sync::Arc::make_mut(&mut state.retired_employees).clear();
                Ok(())
            })
            .unwrap();
        let rows = outcome(&restored, task.id).assignments;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].job_title.as_deref(), Some("Probe the failure"));
        assert_eq!(
            rows[1].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Finished
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// A requeue is a distinct attempt — the row for the generation it
    /// replaces stays beside the fresh one, a live replacement records
    /// superseded rather than fabricating a settle, and a failed retry
    /// is never rewritten as success.
    #[test]
    fn retries_land_as_distinct_history_rows() {
        let root = std::env::temp_dir().join(format!("boss-outcome-retry-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Ship durable history", "criteria")
            .unwrap();
        let employee = admit_ticketed(&service, boss, task.id, "Probe the failure");
        // Drive the first generation to working, then requeue it — the
        // live replacement ends the admission superseded.
        service
            .mark_dispatching(employee.session_id, 1, None, false)
            .unwrap();
        service.mark_working(employee.session_id, 1).unwrap();
        service
            .requeue_employee(employee.session_id, test_ticket(Some(task.id)), |_| {})
            .unwrap();
        let rows = outcome(&service, task.id).assignments;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].generation, 1);
        assert_eq!(
            rows[0].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Superseded
        );
        assert_eq!(rows[1].generation, 2);
        assert!(rows[1].settled.is_none(), "the fresh attempt is live");
        // The second generation's own settle lands on its own row.
        service
            .begin_finishing(employee.session_id, false, false, ExpiryCause::Failed)
            .unwrap();
        service.complete_expiry(employee.session_id, None).unwrap();
        drop(service);
        let restored = BossService::open(root.clone()).unwrap();
        let rows = outcome(&restored, task.id).assignments;
        assert_eq!(rows.len(), 2, "both attempts survive the restart");
        assert_eq!(
            rows[0].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Superseded
        );
        assert_eq!(
            rows[1].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Failed
        );
        // A resumed third attempt appends — the failed row stands.
        restored
            .requeue_employee(employee.session_id, test_ticket(Some(task.id)), |_| {})
            .unwrap();
        let rows = outcome(&restored, task.id).assignments;
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Failed
        );
        assert_eq!(rows[2].generation, 3);
        assert!(rows[2].settled.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    /// Recovery for documents written before assignment rows existed:
    /// roster records fill complete rows, gaps in a ticket's generation
    /// count pair with its recorded interruptions only when the count
    /// matches exactly, and references the outcome already held yield
    /// sparse rows — unavailable, never invented.
    #[test]
    fn legacy_outcomes_recover_honest_assignment_history() {
        let root = std::env::temp_dir().join(format!("boss-outcome-legacy-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service
            .create_outcome(None, "Audit the ledgers", "criteria")
            .unwrap();
        // A retired employee on its third ticketed generation: the two
        // prior admissions provably ended, and its recorded
        // interruptions pair with them in order.
        let mut veteran = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Ledger audit".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        veteran.assignment = Some(Assignment {
            outcome_id: task.id,
            delivery: None,
            after_success: DEFAULT_AFTER_SUCCESS.into(),
            finishes_outcome: false,
            prerequisites: Vec::new(),
        });
        veteran.created_at = Some(1_000);
        veteran.set_lifecycle(EmployeeLifecycle::Expired, 2_500);
        veteran.expiry = Some(EmployeeExpiry::settle(ExpiryCause::Finished));
        let mut ticket = test_ticket(Some(task.id));
        ticket.generation = 3;
        ticket.interruptions = vec![
            InterruptionRecord {
                cause: ExpiryCause::Restarted,
                at: 1_400,
            },
            InterruptionRecord {
                cause: ExpiryCause::ExitedMidTurn,
                at: 1_900,
            },
        ];
        veteran.ticket = Some(ticket);
        let veteran_name = veteran.identity.name.clone();
        // A ticketless record — its generation predates admission
        // tickets — still linked and still live.
        let mut legacy = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Reconcile the books".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        legacy.assignment = Some(Assignment {
            outcome_id: task.id,
            delivery: None,
            after_success: "report up".into(),
            finishes_outcome: false,
            prerequisites: Vec::new(),
        });
        legacy.created_at = Some(1_200);
        let legacy_name = legacy.identity.name.clone();
        // Dangling evidence: a handoff and the finisher pointer name
        // assignments whose roster records are gone.
        let veteran_session = veteran.session_id;
        let legacy_session = legacy.session_id;
        let ghost_handoff = Uuid::new_v4();
        let ghost_finisher = Uuid::new_v4();
        service
            .update(|state| {
                std::sync::Arc::make_mut(&mut state.retired_employees).push(veteran);
                state.employees.push(legacy);
                let task = state
                    .outcomes
                    .iter_mut()
                    .find(|task| task.id == task.id)
                    .unwrap();
                task.handoffs.push(OutcomeHandoff {
                    id: Uuid::new_v4(),
                    assignment: ghost_handoff,
                    attempt: 1,
                    intent: "report up".into(),
                    created_at: 1_100,
                    resolution: None,
                });
                task.finishing_assignment = Some(ghost_finisher);
                Ok(())
            })
            .unwrap();
        drop(service);
        let restored = BossService::open(root.clone()).unwrap();
        let rows = outcome(&restored, task.id).assignments;
        // Order is admission-chronological by the evidence that survives:
        // the veteran's admissions first (its summon predates the ghost
        // handoff's settle), then the ghost handoff at its recorded time,
        // the live legacy record, and the dateless finisher reference
        // last.
        let order: Vec<(Uuid, u64)> = rows
            .iter()
            .map(|row| (row.session, row.generation))
            .collect();
        assert_eq!(
            order,
            [
                (veteran_session, 1),
                (veteran_session, 2),
                (veteran_session, 3),
                (ghost_handoff, 1),
                (legacy_session, 0),
                (ghost_finisher, 0),
            ]
        );
        // The veteran's earlier generations pair with its recorded
        // interruptions — real causes and times, not invented detail.
        assert_eq!(
            rows[0].settled.as_ref().unwrap().cause,
            Some(ExpiryCause::Restarted)
        );
        assert_eq!(rows[0].settled.as_ref().unwrap().at, Some(1_400));
        assert_eq!(
            rows[0].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Failed
        );
        assert_eq!(rows[0].identity.as_ref().unwrap().name, veteran_name);
        assert!(rows[0].assigned_at.is_none(), "the attempt's start is lost");
        assert_eq!(
            rows[1].settled.as_ref().unwrap().cause,
            Some(ExpiryCause::ExitedMidTurn)
        );
        // Its current generation recovers the record — but not the
        // admission time: a third generation's start is not on the
        // ticket, so the row stays honestly undated rather than claiming
        // the original summon.
        assert_eq!(rows[2].job_title.as_deref(), Some("Ledger audit"));
        assert_eq!(rows[2].assigned_at, None);
        assert_eq!(
            rows[2].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Finished
        );
        // The handoff's row proves a finished success — its attempt,
        // intent, and settle time — with identity honestly absent.
        assert_eq!(rows[3].finishes_outcome, Some(false));
        assert_eq!(rows[3].after_success.as_deref(), Some("report up"));
        assert_eq!(
            rows[3].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Finished
        );
        assert!(rows[3].identity.is_none() && rows[3].job_title.is_none());
        // The ticketless record reads as generation 0, still in flight.
        assert_eq!(rows[4].identity.as_ref().unwrap().name, legacy_name);
        assert!(rows[4].settled.is_none());
        // The finisher reference yields only what it can prove — the
        // session and its role; everything else stays unavailable.
        assert_eq!(rows[5].finishes_outcome, Some(true));
        assert!(rows[5].identity.is_none() && rows[5].job_title.is_none());
        assert!(rows[5].assigned_at.is_none());
        assert_eq!(
            rows[5].settled.as_ref().unwrap().verdict,
            AssignmentVerdict::Unavailable
        );
        // The pass is idempotent — a second open recovers nothing twice.
        drop(restored);
        let again = BossService::open(root.clone()).unwrap();
        let rows = outcome(&again, task.id).assignments;
        assert_eq!(
            rows.iter()
                .map(|row| (row.session, row.generation))
                .collect::<Vec<_>>(),
            order
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// Owner-only bookkeeping: employees cannot create, transition,
    /// resolve, or annotate outcomes — the boss and the human can.
    #[test]
    fn outcome_bookkeeping_is_owner_only() {
        let root = std::env::temp_dir().join(format!("boss-outcome-owner-{}", Uuid::new_v4()));
        let (service, boss) = outcome_fixture(&root);
        let task = service.create_outcome(None, "Repair", "criteria").unwrap();
        let employee = admit(&service, boss, "Worker", None);
        for result in [
            service
                .create_outcome(Some(employee.session_id), "Sneaky", "criteria")
                .map(|_| ()),
            service
                .set_outcome_state(
                    Some(employee.session_id),
                    task.id,
                    OutcomeState::Cancelled,
                    None,
                )
                .map(|_| ()),
            service
                .set_outcome_waiting(Some(employee.session_id), task.id, None, None)
                .map(|_| ()),
        ] {
            assert!(result.is_err(), "an employee mutated outcome records");
        }
        // The boss principal and the human may.
        service
            .create_outcome(Some(boss), "Legitimate", "criteria")
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
