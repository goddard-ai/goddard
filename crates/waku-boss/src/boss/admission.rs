//! Employee ticket admission, dispatch state, and wave bookkeeping.

use super::assignments::record_assignment_superseded;
use super::*;
use anyhow::{Context as _, bail};
use uuid::Uuid;
use waku_protocol::boss::{
    AdmissionBlocker, AssistantDelivery, BossEmployee, BossResourcePolicy, BossState, BossWave,
    DispatchNotification, EmployeeLifecycle, ModelLimit, NewOutcome, SummonTicket, WaveMember,
    WaveMemberOutcome, WaveNotification,
};
use waku_protocol::model::ProviderKind;

impl BossService {
    pub fn clear_employee_prompt_queue(&self, session_id: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(ticket) = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
                .and_then(|employee| employee.ticket.as_mut())
            {
                ticket.prompt.clear();
                ticket.pending_prompts.clear();
                ticket.transferred_prompt_ids.clear();
            }
            Ok(())
        })
    }

    /// The queue root an employee's supervisor chain ends at: the boss
    /// session or a planning session. Strict FIFO is per root — only the
    /// group's oldest queued sequence may dispatch.
    fn queue_root(state: &BossState, employee: &BossEmployee) -> Uuid {
        let mut current = employee.supervisor_id;
        for _ in 0..state.employees.len() {
            let Some(parent) = state
                .employees
                .iter()
                .find(|entry| entry.session_id == current)
            else {
                return current;
            };
            current = parent.supervisor_id;
        }
        current
    }

    /// Every queued ticket in sequence order — position and blocked
    /// display read this, the scheduler reads `queued_heads`.
    pub fn queued(&self) -> Vec<BossEmployee> {
        let state = self.state.lock();
        let mut queued: Vec<BossEmployee> = state
            .employees
            .iter()
            .filter(|entry| entry.lifecycle() == EmployeeLifecycle::Queued)
            .cloned()
            .collect();
        queued.sort_by_key(|entry| entry.ticket.as_ref().map(|ticket| ticket.sequence));
        queued
    }

    /// All queued tickets in admission order. A committed force-start
    /// leads, then declared priority chooses which ticket is attempted
    /// first; sequence breaks ties. A blocked ticket does not prevent
    /// later tickets from being considered in the same pass.
    pub fn queued_heads(&self) -> Vec<BossEmployee> {
        let state = self.state.lock();
        let mut queued: Vec<&BossEmployee> = state
            .employees
            .iter()
            .filter(|entry| entry.lifecycle() == EmployeeLifecycle::Queued)
            .collect();
        queued.sort_by(|left, right| left.admission_order(right));
        queued.into_iter().cloned().collect()
    }

    /// The employee's position inside its own queue group, 1-based —
    /// `None` when it is not waiting.
    pub fn queue_position(&self, session: Uuid) -> Option<u64> {
        self.employee_with_queue_position(session)
            .and_then(|(_, position)| position)
    }

    /// Snapshot lifecycle, admission blockers, and queue position together so
    /// a concurrent dispatch cannot produce a mixed summon response.
    pub fn employee_with_queue_position(
        &self,
        session: Uuid,
    ) -> Option<(BossEmployee, Option<u64>)> {
        let state = self.state.lock();
        let employee = state
            .employees
            .iter()
            .find(|entry| entry.session_id == session)?;
        let position = if employee.lifecycle() == EmployeeLifecycle::Queued {
            let root = Self::queue_root(&state, employee);
            employee.ticket.as_ref()?;
            Some(
                state
                    .employees
                    .iter()
                    .filter(|entry| {
                        entry.lifecycle() == EmployeeLifecycle::Queued
                            && Self::queue_root(&state, entry) == root
                            && entry.admission_order(employee) != std::cmp::Ordering::Greater
                    })
                    .count() as u64,
            )
        } else {
            None
        };
        Some((employee.clone(), position))
    }

    /// Persist an accepted admission: the employee joins the roster as
    /// `queued` with its assigned sequence stamped — one durable ticket
    /// covering the employee, its envelope, and its queue position.
    pub fn enqueue_ticket(
        &self,
        mut employee: BossEmployee,
        ticket: SummonTicket,
    ) -> anyhow::Result<BossEmployee> {
        self.update(|state| Self::enqueue_employee(state, &mut employee, ticket))?;
        Ok(employee)
    }

    /// Commit a summon and all its outcome bookkeeping in one write. Failed
    /// validation or persistence leaves neither an orphan parent nor a
    /// partially admitted finishing assignment.
    pub fn enqueue_assignment(
        &self,
        employee: BossEmployee,
        ticket: SummonTicket,
        new_outcome: Option<NewOutcome>,
        finishes_outcome: bool,
        after_success: Option<String>,
        prerequisites: Vec<Uuid>,
    ) -> anyhow::Result<BossEmployee> {
        self.enqueue_assignment_with(
            employee,
            ticket,
            new_outcome,
            finishes_outcome,
            after_success,
            prerequisites,
            None,
            None,
            None,
            None,
        )
    }

    pub fn enqueue_assignment_with(
        &self,
        mut employee: BossEmployee,
        mut ticket: SummonTicket,
        new_outcome: Option<NewOutcome>,
        finishes_outcome: bool,
        after_success: Option<String>,
        prerequisites: Vec<Uuid>,
        actor_delivery: Option<AssistantDelivery>,
        chat_prompt: Option<Uuid>,
        chat_project: Option<Uuid>,
        host: Option<&mut dyn crate::SessionCommit>,
    ) -> anyhow::Result<BossEmployee> {
        let change = |state: &mut BossState| {
            anyhow::ensure!(
                !state.chat_requests.iter().any(|request| {
                    request.status == waku_protocol::boss_chat::RequestStatus::Cancelled
                        && (request.coordinator_session == Some(employee.supervisor_id)
                            || request.employees.contains(&employee.supervisor_id))
                }),
                "Boss Chat request was cancelled"
            );
            employee.assignment = Self::resolve_assignment(
                state,
                ticket.outcome_id,
                new_outcome,
                finishes_outcome,
                after_success,
                prerequisites,
                employee.plan_id,
                actor_delivery,
            )?;
            ticket.outcome_id = employee.assignment.as_ref().map(|link| link.outcome_id);
            if let Some(assignment) = employee
                .assignment
                .as_ref()
                .filter(|assignment| assignment.finishes_outcome)
            {
                let outcome = state
                    .outcomes
                    .iter_mut()
                    .find(|outcome| outcome.id == assignment.outcome_id)
                    .expect("assignment parent validated above");
                outcome.finishing_assignment = Some(employee.session_id);
                outcome.completion_conflict = None;
            }
            Self::enqueue_employee(state, &mut employee, ticket)?;
            crate::boss_chat::attach_employee(state, chat_prompt, &employee, chat_project);
            if crate::boss_chat::waiting_for_local_approval(&employee) {
                crate::boss_chat::reconcile_chat_employee(state, employee.session_id)?;
            }
            if actor_delivery.is_some() {
                use waku_protocol::boss_chat::RequestStatus;
                // Reject the whole admission if the requested delivery has no recipient.
                let request = crate::boss_chat::chat_assignment_request(state, &employee)
                    .map(|index| &state.chat_requests[index]);
                anyhow::ensure!(
                    employee.work_goal == waku_protocol::boss::EmployeeGoal::Actor
                        && request.is_some_and(|request| {
                            matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
                        }),
                    "Actor delivery requires a direct assignment from an active Boss Chat request"
                );
            }
            Ok(())
        };
        if let Some(host) = host {
            self.update_with_session(change, host)?;
        } else {
            self.update(change)?;
        }
        Ok(employee)
    }

    pub(crate) fn enqueue_employee(
        state: &mut BossState,
        employee: &mut BossEmployee,
        mut ticket: SummonTicket,
    ) -> anyhow::Result<()> {
        let now = waku_protocol::model::unix_time();
        validate_employee_name(state, &employee.identity.name)?;
        plan_contract::validate_binding(state, employee)?;
        state.next_sequence = state
            .next_sequence
            .checked_add(1)
            .context("employee sequence exhausted")?;
        employee.number = Some(state.next_sequence);
        ticket.sequence = state.next_sequence;
        employee.set_lifecycle(EmployeeLifecycle::Queued, now);
        employee.queued_at = Some(now);
        if let Some(group) = ticket.group_id.clone() {
            join_wave(state, &group, employee);
        }
        employee.ticket = Some(ticket);
        state.employees.push(employee.clone());
        record_assignment_admission(state, employee, now);
        Ok(())
    }

    /// Park a follow-up on a queued ticket — it joins the dispatch
    /// envelope in submission order and survives restart. Working or
    /// finished employees reject with `false`.
    pub fn append_queued_prompt(&self, session: Uuid, prompt: String) -> anyhow::Result<bool> {
        let mut appended = false;
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            if entry.lifecycle() != EmployeeLifecycle::Queued {
                return Ok(());
            }
            if let Some(ticket) = &mut entry.ticket {
                ticket.pending_prompts.push(prompt);
                appended = true;
            }
            Ok(())
        })?;
        Ok(appended)
    }

    /// Commit a human force-start on a queued ticket — the durable flag
    /// the scheduler reads as burst claim plus queue head. Idempotent:
    /// repeats and a ticket that already left the queue report `false`
    /// without writing, and the caller resolves the settled state.
    pub fn force_start_employee(&self, session: Uuid) -> anyhow::Result<bool> {
        let mut flagged = false;
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            if entry.lifecycle() != EmployeeLifecycle::Queued {
                return Ok(());
            }
            if let Some(ticket) = &mut entry.ticket {
                ticket.force_start = true;
                flagged = true;
            }
            Ok(())
        })?;
        Ok(flagged)
    }

    /// Rewrite a queued ticket's resolved selection — `setModel` keeps
    /// the ticket's sequence, so a model change never buys queue position.
    /// Working generations reject; the caller re-queues those itself.
    pub fn reticket(
        &self,
        session: Uuid,
        change: impl FnOnce(&mut SummonTicket),
    ) -> anyhow::Result<bool> {
        let mut done = false;
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            if entry.lifecycle() != EmployeeLifecycle::Queued {
                return Ok(());
            }
            if let Some(ticket) = &mut entry.ticket {
                let selection = (ticket.provider, ticket.model.clone());
                let approval = ticket.local_write_approved;
                change(ticket);
                // A queued reconfigure cannot transfer a human's exemption
                // to another model pool without a fresh composer submission.
                if selection.0 != ticket.provider || selection.1 != ticket.model {
                    ticket.human_interaction = false;
                }
                done = true;
                if approval != ticket.local_write_approved {
                    crate::boss_chat::reconcile_chat_employee(state, session)?;
                }
            }
            Ok(())
        })?;
        Ok(done)
    }

    /// Park a resource-set change on a working employee's ticket: the
    /// scheduler retries admission for `resources` under `reservation`
    /// — a fresh id distinct from the held claim's — and
    /// [`Self::apply_resource_update`] swaps it in once granted. Naming
    /// the currently held set cancels a parked update instead. `base`
    /// supplies a ticket for employees whose record predates them, like
    /// `requeue_employee`. Returns the superseded pending reservation
    /// id, still owed a broker release by the caller.
    pub fn request_resource_update(
        &self,
        session: Uuid,
        base: SummonTicket,
        resources: waku_protocol::resources::ResourceSet,
        reservation: Uuid,
    ) -> anyhow::Result<Option<Uuid>> {
        let mut replaced = None;
        self.update(|state| {
            let entry = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .context("employee record is missing")?;
            // A ticketless `queued` record is a pre-ticket employee the
            // lifecycle fold reports as working — its update rides the
            // synthesized ticket `base` supplies.
            let working = entry.lifecycle() == EmployeeLifecycle::Working
                || (entry.lifecycle() == EmployeeLifecycle::Queued && entry.ticket.is_none());
            if !working {
                bail!("employee is not running — its ticket cannot hold a resource update");
            }
            let mut ticket = entry.ticket.take().unwrap_or(base);
            replaced = ticket.pending_reservation.take();
            if ticket.resources == resources {
                // Naming the held set retires a parked update without
                // re-admitting.
                ticket.pending_resources = None;
                ticket.blocked_by.clear();
            } else {
                ticket.pending_resources = Some(resources);
                ticket.pending_reservation = Some(reservation);
            }
            entry.ticket = Some(ticket);
            Ok(())
        })?;
        Ok(replaced)
    }

    /// Employees carrying a parked resource update — the scheduler's
    /// second pass tries their admissions each wake. A parked set only
    /// ever lives on a running employee's ticket: queued tickets edit
    /// `resources` outright and expiry clears the fields, so the parked
    /// set alone is the signal.
    pub fn pending_resource_updates(&self) -> Vec<BossEmployee> {
        self.state
            .lock()
            .employees
            .iter()
            .filter(|entry| {
                entry
                    .ticket
                    .as_ref()
                    .is_some_and(|ticket| ticket.pending_resources.is_some())
            })
            .cloned()
            .collect()
    }

    /// Settle a granted resource update: on a matching parked id the new
    /// set and reservation replace the ticket's — `true` plus the
    /// previous reservation id still owed a broker release by the
    /// caller. Anything else — a superseded update, a requeue that
    /// folded the set into a fresh admission, a record that left
    /// `working` — is stale: `false`, and the caller releases the grant
    /// it just took.
    pub fn apply_resource_update(
        &self,
        session: Uuid,
        reservation: Uuid,
    ) -> anyhow::Result<(bool, Option<Uuid>)> {
        let mut swapped = (false, None);
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            let Some(ticket) = &mut entry.ticket else {
                return Ok(());
            };
            // The parked id match is the state check: a requeue folds
            // the set and takes the id, and expiry takes it too — only
            // the exact update this grant answers may swap in.
            if ticket.pending_reservation != Some(reservation) {
                return Ok(());
            }
            if let Some(resources) = ticket.pending_resources.take() {
                ticket.resources = resources;
            }
            ticket.pending_reservation = None;
            ticket.blocked_by.clear();
            swapped = (true, ticket.reservation.replace(reservation));
            Ok(())
        })?;
        Ok(swapped)
    }

    /// Grant a queued ticket its claims and move it to `dispatching`.
    /// `false` means the generation went stale — the ticket was stopped
    /// or re-admitted while the broker grant was in flight, and the
    /// caller must release what it just took. `revival` reports the
    /// caller's read on the admission: a requeue behind an
    /// already-started session validates its binding without the
    /// first-dispatch scope gates, so a since-closed outcome or plan
    /// cannot strand the prompts that re-admitted it.
    pub fn mark_dispatching(
        &self,
        session: Uuid,
        generation: u64,
        reservation: Option<Uuid>,
        revival: bool,
    ) -> anyhow::Result<bool> {
        let mut marked = false;
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            let stale = entry.cancelled
                || entry.lifecycle() != EmployeeLifecycle::Queued
                || entry
                    .ticket
                    .as_ref()
                    .is_none_or(|ticket| ticket.generation != generation);
            if stale {
                return Ok(());
            }
            if revival {
                plan_contract::validate_revived_binding(state, entry)?;
            } else {
                plan_contract::validate_binding(state, entry)?;
            }
            let entry = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .expect("queued employee checked above");
            entry.set_lifecycle(EmployeeLifecycle::Dispatching, 0);
            entry.queued_at = None;
            if let Some(ticket) = &mut entry.ticket {
                ticket.reservation = reservation.or(ticket.reservation);
                ticket.blocked_by.clear();
            }
            marked = true;
            Ok(())
        })?;
        Ok(marked)
    }

    /// The launch intent landed: the initial prompt reached the provider,
    /// or the re-admitted employee's slot is confirmed held. `false`
    /// settles a stale generation — the launch result is discarded.
    pub fn mark_working(&self, session: Uuid, generation: u64) -> anyhow::Result<bool> {
        let mut marked = false;
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            let stale = entry.lifecycle() != EmployeeLifecycle::Dispatching
                || entry
                    .ticket
                    .as_ref()
                    .is_none_or(|ticket| ticket.generation != generation);
            if stale {
                return Ok(());
            }
            entry.set_lifecycle(EmployeeLifecycle::Working, 0);
            marked = true;
            Ok(())
        })?;
        Ok(marked)
    }

    /// Record why a queued head cannot dispatch — cleared by the next
    /// grant. Skips the write (and the revision bump that would redraw
    /// clients) when the reasons are unchanged.
    pub fn record_blocked(
        &self,
        session: Uuid,
        blockers: Vec<AdmissionBlocker>,
    ) -> anyhow::Result<()> {
        if self
            .employee(session)
            .and_then(|entry| entry.ticket)
            .is_some_and(|ticket| ticket.blocked_by == blockers)
        {
            return Ok(());
        }
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            // A working employee carries a wait reason too when its parked
            // resource update cannot grant.
            let waits = entry.lifecycle() == EmployeeLifecycle::Queued
                || entry
                    .ticket
                    .as_ref()
                    .is_some_and(|ticket| ticket.pending_resources.is_some());
            if waits && let Some(ticket) = &mut entry.ticket {
                ticket.blocked_by = blockers;
            }
            Ok(())
        })
    }

    /// Re-enter an employee into admission: a fresh generation and a new
    /// sequence at the tail — resurrection never inherits queue position.
    /// The employee record revives (from the roster or retirement) as
    /// `queued`. The previous ticket is kept and adjusted; `base` supplies
    /// one for employees summoned before tickets existed. A parked
    /// resource update folds into the fresh admission wholesale rather
    /// than surviving as a second try. Returns the employee plus every
    /// reservation id still owed a broker release by the caller — the
    /// previous generation's claim and a parked update's id.
    pub fn requeue_employee(
        &self,
        session: Uuid,
        base: SummonTicket,
        adjust: impl FnOnce(&mut SummonTicket),
    ) -> anyhow::Result<(BossEmployee, Vec<Uuid>)> {
        // A missing or unassignable role must not resume as a silently
        // generic Employee — the caller hears the error and picks a
        // replacement through `setPersona` (or the base alone).
        self.ensure_employee_role(session)?;
        let now = waku_protocol::model::unix_time();
        let mut outcome = None;
        self.update(|state| {
            if let Some(reason) = state.employee_prompt_control(session).reason {
                bail!("{reason}");
            }
            crate::chains::requeue_employee_attempt(state, session)?;
            let previous = state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|entry| entry.session_id == session)
                .and_then(|entry| entry.ticket.clone());
            let generation = previous.as_ref().map(|t| t.generation).unwrap_or(0) + 1;
            let mut ticket = previous.unwrap_or(base);
            let mut stale_reservations = Vec::new();
            stale_reservations.extend(ticket.reservation.take());
            stale_reservations.extend(ticket.pending_reservation.take());
            if let Some(resources) = ticket.pending_resources.take() {
                ticket.resources = resources;
            }
            ticket.blocked_by.clear();
            ticket.dispatch_event = None;
            ticket.human_interaction = false;
            // A requeue is a new admission, not a retry of the one the
            // human forced — the spent intent does not transfer.
            ticket.force_start = false;
            adjust(&mut ticket);
            state.next_sequence = state.next_sequence.saturating_add(1);
            ticket.sequence = state.next_sequence;
            ticket.generation = generation;
            let employee = if let Some(index) = state
                .employees
                .iter()
                .position(|entry| entry.session_id == session)
            {
                &mut state.employees[index]
            } else if let Some(index) = state
                .retired_employees
                .iter()
                .position(|entry| entry.session_id == session)
            {
                let entry = std::sync::Arc::make_mut(&mut state.retired_employees).remove(index);
                if state
                    .employees
                    .iter()
                    .any(|active| active.identity.name == entry.identity.name)
                {
                    bail!("name has been reused; summon a new employee");
                }
                state.employees.push(entry);
                state.employees.last_mut().unwrap()
            } else {
                return Ok(());
            };
            employee.set_lifecycle(EmployeeLifecycle::Queued, now);
            employee.expired_at = None;
            employee.retired_at = None;
            employee.blocker = None;
            employee.blocker_event_id = None;
            employee.plan_readiness = None;
            employee.cancelled = false;
            employee.expiry = None;
            // Boss authority belongs to the summon that granted it — a
            // re-admission starts the next assignment without it.
            employee.boss_authority = false;
            employee.queued_at = Some(now);
            employee.ticket = Some(ticket);
            let snapshot = employee.clone();
            outcome = Some((snapshot.clone(), stale_reservations));
            // A re-admitted member is back in flight — its recorded
            // outcome clears, and a resolved wave reopens for one more
            // resolution.
            wave_member_in_flight(state, session);
            // The admission the requeue replaces ends superseded; the
            // fresh generation's row lands beside it so retries stay
            // distinct entries rather than rewrites.
            record_assignment_superseded(state, &snapshot, generation - 1, now);
            record_assignment_admission(state, &snapshot, now);
            Ok(())
        })?;
        outcome.context("not a Boss employee")
    }

    /// Atomically replace the admission policy. `expected_revision`
    /// guards lost-update races between boss and human callers; the
    /// returned document is what was persisted.
    pub fn set_resource_policy(
        &self,
        caller: Option<Uuid>,
        expected_revision: u64,
        model_limits: Vec<ModelLimit>,
        host: Option<waku_protocol::resources::ResourcePolicy>,
    ) -> anyhow::Result<BossResourcePolicy> {
        if caller.is_some_and(|id| !self.has_boss_authority(id)) {
            bail!("only the boss or a human can set the resource policy");
        }
        for rule in &model_limits {
            if rule.model.trim().is_empty() {
                bail!("model limit rules need a model id");
            }
            if rule.live_limit > rule.hard_cap {
                bail!(
                    "{} / {} liveLimit cannot exceed hardCap",
                    rule.provider.display_name(),
                    rule.model
                );
            }
        }
        let mut applied = None;
        self.update(|state| {
            if state.resource_policy.revision != expected_revision {
                bail!(
                    "resource policy revision mismatch: expected {expected_revision}, have {}",
                    state.resource_policy.revision
                );
            }
            state.resource_policy = BossResourcePolicy {
                revision: expected_revision + 1,
                model_limits,
                host,
            };
            applied = Some(state.resource_policy.clone());
            Ok(())
        })?;
        Ok(applied.unwrap())
    }

    /// The policy rule a resolved provider+model counts against — `None`
    /// imposes no model cap.
    pub fn model_limit(&self, provider: ProviderKind, model: &str) -> Option<ModelLimit> {
        self.state
            .lock()
            .resource_policy
            .model_limits
            .iter()
            .find(|rule| rule.provider == provider && rule.model == model)
            .cloned()
    }

    /// Record a dispatch notification in the durable outbox and return
    /// its event id — delivery dedupes on it, so a restart can re-drive
    /// the same entry instead of guessing whether it went out.
    pub fn outbox_push(
        &self,
        session: Uuid,
        generation: u64,
        provider: ProviderKind,
        model: String,
        outcome_id: Option<Uuid>,
    ) -> anyhow::Result<u64> {
        let now = waku_protocol::model::unix_time();
        let mut id = 0;
        self.update(|state| {
            state.next_event_id = state.next_event_id.saturating_add(1);
            id = state.next_event_id;
            state.outbox.push(DispatchNotification {
                id,
                session_id: session,
                generation,
                provider,
                model,
                outcome_id,
                created_at: now,
                delivered_at: None,
            });
            Ok(())
        })?;
        Ok(id)
    }

    /// Notifications still owed a supervisor.
    pub fn outbox_pending(&self) -> Vec<DispatchNotification> {
        self.state
            .lock()
            .outbox
            .iter()
            .filter(|entry| entry.delivered_at.is_none())
            .cloned()
            .collect()
    }

    /// A notification reached its supervisor's durable prompt queue —
    /// parked or delivered, it can no longer be lost.
    pub fn outbox_mark_delivered(&self, id: u64) -> anyhow::Result<()> {
        let now = waku_protocol::model::unix_time();
        self.update(|state| {
            if let Some(entry) = state.outbox.iter_mut().find(|entry| entry.id == id) {
                entry.delivered_at = Some(now);
            }
            Ok(())
        })
    }

    /// Wave-resolution notices still owed a supervisor.
    pub fn wave_outbox_pending(&self) -> Vec<WaveNotification> {
        self.state
            .lock()
            .wave_outbox
            .iter()
            .filter(|entry| entry.delivered_at.is_none())
            .cloned()
            .collect()
    }

    /// A wave notice reached its supervisor's durable prompt queue.
    pub fn wave_outbox_mark_delivered(&self, id: u64) -> anyhow::Result<()> {
        let now = waku_protocol::model::unix_time();
        self.update(|state| {
            if let Some(entry) = state.wave_outbox.iter_mut().find(|entry| entry.id == id) {
                entry.delivered_at = Some(now);
            }
            Ok(())
        })
    }

    /// Revert a `dispatching` ticket whose launch never reached the
    /// provider — a crash between grant and prompt leaves it here, and
    /// recovery puts it back in line rather than reporting an
    /// interruption for a job that never started.
    pub fn revert_dispatch(&self, session: Uuid) -> anyhow::Result<()> {
        let now = waku_protocol::model::unix_time();
        self.update(|state| {
            let Some(entry) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
            else {
                return Ok(());
            };
            if entry.lifecycle() == EmployeeLifecycle::Dispatching {
                entry.set_lifecycle(EmployeeLifecycle::Queued, now);
                entry.queued_at = Some(now);
                if let Some(ticket) = &mut entry.ticket {
                    ticket.reservation = None;
                }
            }
            Ok(())
        })
    }
}

/// Admit the employee under its ticket's wave id — first admission
/// creates the record, later ones append. A member joining a resolved
/// wave reopens it: the enlarged membership resolves once more.
fn join_wave(state: &mut BossState, group: &str, employee: &BossEmployee) {
    let member = WaveMember {
        session_id: employee.session_id,
        outcome: None,
    };
    match state.waves.iter_mut().find(|wave| wave.id == group) {
        Some(wave) => {
            wave.resolved_at = None;
            if !wave
                .members
                .iter()
                .any(|entry| entry.session_id == employee.session_id)
            {
                wave.members.push(member);
            }
        }
        None => state.waves.push(BossWave {
            id: group.to_owned(),
            supervisor_id: employee.supervisor_id,
            members: vec![member],
            resolved_at: None,
        }),
    }
}

/// A member re-entered admission or revived — it is in flight again, so
/// its recorded outcome clears and a resolved wave reopens.
pub(super) fn wave_member_in_flight(state: &mut BossState, session: Uuid) {
    for wave in &mut state.waves {
        if let Some(member) = wave
            .members
            .iter_mut()
            .find(|entry| entry.session_id == session)
        {
            member.outcome = None;
            wave.resolved_at = None;
        }
    }
}

/// Record a member's terminal outcome inside the state update that
/// commits it, then resolve the wave when every member has one: tally
/// the membership, stamp `resolved_at`, and park the completion notice
/// in `wave_outbox` — one durable write, so a restart can neither lose
/// the resolution nor fire it twice.
pub(super) fn record_wave_outcome(
    state: &mut BossState,
    group: &str,
    session: Uuid,
    supervisor_id: Uuid,
    outcome: WaveMemberOutcome,
    now: u64,
) {
    let wave = match state.waves.iter_mut().find(|wave| wave.id == group) {
        Some(wave) => wave,
        None => {
            // A summon written before wave records existed — build the
            // record late so the group still resolves.
            state.waves.push(BossWave {
                id: group.to_owned(),
                supervisor_id,
                members: Vec::new(),
                resolved_at: None,
            });
            state.waves.last_mut().unwrap()
        }
    };
    match wave
        .members
        .iter_mut()
        .find(|entry| entry.session_id == session)
    {
        Some(member) => member.outcome = Some(outcome),
        None => wave.members.push(WaveMember {
            session_id: session,
            outcome: Some(outcome),
        }),
    }
    if wave.resolved_at.is_none()
        && !wave.members.is_empty()
        && wave.members.iter().all(|entry| entry.outcome.is_some())
    {
        wave.resolved_at = Some(now);
        let tally = |outcome| {
            wave.members
                .iter()
                .filter(|entry| entry.outcome == Some(outcome))
                .count() as u32
        };
        state.next_event_id = state.next_event_id.saturating_add(1);
        state.wave_outbox.push(WaveNotification {
            id: state.next_event_id,
            wave_id: group.to_owned(),
            supervisor_id: wave.supervisor_id,
            finished: tally(WaveMemberOutcome::Finished),
            failed: tally(WaveMemberOutcome::Failed),
            cancelled: tally(WaveMemberOutcome::Cancelled),
            created_at: now,
            delivered_at: None,
        });
    }
}

/// Startup repair: a member whose outcome never landed — an expiry path
/// that predates waves, or a crash between writes — would stall its wave
/// forever. Fold every expired member's record back into the tally, then
/// resolve whatever went all-terminal; the pushed notice drains through
/// the normal outbox delivery.
pub(super) fn reconcile_waves(state: &mut BossState, now: u64) {
    let expired: Vec<(Uuid, WaveMemberOutcome, Uuid)> = state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .filter(|entry| entry.lifecycle() == EmployeeLifecycle::Expired)
        .map(|entry| {
            let outcome = if entry.cancelled {
                WaveMemberOutcome::Cancelled
            } else if entry.blocker.is_some() {
                WaveMemberOutcome::Failed
            } else {
                WaveMemberOutcome::Finished
            };
            (entry.session_id, outcome, entry.supervisor_id)
        })
        .collect();
    let groups: Vec<String> = state
        .waves
        .iter()
        .filter(|wave| wave.resolved_at.is_none())
        .flat_map(|wave| {
            wave.members
                .iter()
                .filter(|member| member.outcome.is_none())
                .map(|_| wave.id.clone())
                .collect::<Vec<_>>()
        })
        .collect();
    for group in groups {
        let members: Vec<Uuid> = state
            .waves
            .iter()
            .find(|wave| wave.id == group)
            .map(|wave| {
                wave.members
                    .iter()
                    .filter(|member| member.outcome.is_none())
                    .map(|member| member.session_id)
                    .collect()
            })
            .unwrap_or_default();
        for session in members {
            if let Some((_, outcome, supervisor)) = expired.iter().find(|(id, _, _)| *id == session)
            {
                record_wave_outcome(state, &group, session, *supervisor, *outcome, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use waku_protocol::boss::{EmployeeGoal, ExpiryCause};

    /// A member admitted under a `groupId` joins the wave in the same
    /// durable write; when the last member commits to terminal the wave
    /// resolves into exactly one outbox notice — and re-admission reopens
    /// it for one more.
    #[test]
    fn a_wave_resolves_once_and_reopens_on_readmission() {
        let root = std::env::temp_dir().join(format!("boss-wave-{}", Uuid::new_v4()));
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
            full_access: false,
            pending_prompts: Vec::new(),
            transferred_prompt_ids: Vec::new(),
            group_id: Some("wave".into()),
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
                    EmployeeGoal::Actor,
                    None,
                )
                .unwrap()
        };
        let first = member("A");
        let second = member("B");
        service.enqueue_ticket(first.clone(), ticket()).unwrap();
        service.enqueue_ticket(second.clone(), ticket()).unwrap();
        let wave = &service.document().waves[0];
        assert_eq!(wave.supervisor_id, boss);
        assert_eq!(wave.members.len(), 2);
        assert!(wave.resolved_at.is_none());

        service
            .begin_finishing(first.session_id, false, false, ExpiryCause::Finished)
            .unwrap();
        service.complete_expiry(first.session_id, None).unwrap();
        assert!(
            service.document().wave_outbox.is_empty(),
            "one member still in flight — no notice yet"
        );
        service
            .begin_finishing(second.session_id, false, false, ExpiryCause::Finished)
            .unwrap();
        service.complete_expiry(second.session_id, None).unwrap();
        let document = service.document();
        let wave = &document.waves[0];
        assert!(wave.resolved_at.is_some());
        assert_eq!(document.wave_outbox.len(), 1);
        assert_eq!(document.wave_outbox[0].wave_id, "wave");
        assert_eq!(document.wave_outbox[0].finished, 2);
        assert_eq!(document.wave_outbox[0].supervisor_id, boss);

        // Re-admission puts the member back in flight: the wave reopens,
        // then resolves once more when it settles.
        service
            .requeue_employee(first.session_id, ticket(), |_| {})
            .unwrap();
        let wave = &service.document().waves[0];
        assert!(wave.resolved_at.is_none());
        assert!(
            wave.members
                .iter()
                .find(|member| member.session_id == first.session_id)
                .unwrap()
                .outcome
                .is_none()
        );
        service
            .begin_finishing(first.session_id, false, false, ExpiryCause::Finished)
            .unwrap();
        let document = service.document();
        assert!(document.waves[0].resolved_at.is_some());
        assert_eq!(
            document.wave_outbox.len(),
            2,
            "a distinct resolution, not a repeat"
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// A parked resource update rides the ticket until its swap applies:
    /// `request_resource_update` only lands on `working`, the apply CAS
    /// installs the new set and hands the old claim back, a requeue
    /// folds the parked set into the fresh admission, and expiry returns
    /// every live reservation id for release.
    #[test]
    fn resource_updates_park_swap_and_fold_into_a_requeue() {
        let root = std::env::temp_dir().join(format!("boss-resupd-{}", Uuid::new_v4()));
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
        };
        let builds = |count: u32| waku_protocol::resources::ResourceSet {
            native_builds: count,
            ..Default::default()
        };
        let employee = service
            .prepare_employee(
                boss,
                Some(persona),
                "Job".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        let session = employee.session_id;
        service.enqueue_ticket(employee, ticket()).unwrap();

        // Queued tickets cannot park an update — they edit `resources`.
        assert!(
            service
                .request_resource_update(session, ticket(), builds(1), Uuid::new_v4())
                .is_err()
        );

        let held = Uuid::new_v4();
        service
            .mark_dispatching(session, 1, Some(held), false)
            .unwrap();
        service.mark_working(session, 1).unwrap();

        let update = Uuid::new_v4();
        assert_eq!(
            service
                .request_resource_update(session, ticket(), builds(1), update)
                .unwrap(),
            None
        );
        assert_eq!(service.pending_resource_updates().len(), 1);
        // A stale apply settles nothing and hands nothing back.
        assert_eq!(
            service
                .apply_resource_update(session, Uuid::new_v4())
                .unwrap(),
            (false, None)
        );
        // The matching apply swaps: new set, new reservation, old claim
        // back for the caller's release.
        assert_eq!(
            service.apply_resource_update(session, update).unwrap(),
            (true, Some(held))
        );
        let settled = service.employee(session).unwrap().ticket.unwrap();
        assert_eq!(settled.resources.native_builds, 1);
        assert_eq!(settled.reservation, Some(update));
        assert!(settled.pending_reservation.is_none());

        // A requeue folds a parked update into the fresh admission and
        // returns every live claim — the held swap and the parked id —
        // for the caller's release.
        let next = Uuid::new_v4();
        service
            .request_resource_update(session, ticket(), builds(2), next)
            .unwrap();
        let (_employee, stale) = service.requeue_employee(session, ticket(), |_| {}).unwrap();
        let requeued = service.employee(session).unwrap().ticket.unwrap();
        assert_eq!(requeued.resources.native_builds, 2);
        assert!(requeued.pending_reservation.is_none());
        assert!(requeued.pending_resources.is_none());
        assert!(stale.contains(&update));
        assert!(stale.contains(&next));

        // Expiry hands back both a held reservation and a parked update
        // id so nothing leaks mid-flight.
        let held_two = Uuid::new_v4();
        service
            .mark_dispatching(session, 2, Some(held_two), false)
            .unwrap();
        service.mark_working(session, 2).unwrap();
        let parked = Uuid::new_v4();
        service
            .request_resource_update(session, ticket(), builds(1), parked)
            .unwrap();
        service
            .begin_finishing(session, false, false, ExpiryCause::Finished)
            .unwrap();
        let released = service.complete_expiry(session, None).unwrap().reservations;
        assert!(released.contains(&held_two));
        assert!(released.contains(&parked));
        fs::remove_dir_all(root).unwrap();
    }

    /// A member expired before its outcome could land — an old document,
    /// or a crash between writes — still resolves its wave: opening the
    /// service folds expired member records into the tally.
    #[test]
    fn a_wave_reconciles_an_expired_member_missing_its_outcome() {
        let root = std::env::temp_dir().join(format!("boss-wave-heal-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let persona = service.document().personas[0].id;
        let employee = service
            .prepare_employee(
                boss,
                Some(persona),
                "Job".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        let session_id = employee.session_id;
        // The wave record with the member still in flight, and an expired
        // employee that never reported an outcome — the state a write
        // interrupted mid-flight leaves behind.
        service
            .update(|state| {
                state.waves.push(BossWave {
                    id: "wave".into(),
                    supervisor_id: boss,
                    members: vec![WaveMember {
                        session_id,
                        outcome: None,
                    }],
                    resolved_at: None,
                });
                let mut employee = employee;
                employee.expired_at = Some(1);
                employee.set_lifecycle(EmployeeLifecycle::Expired, 1);
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        let reopened = BossService::open(root.clone()).unwrap();
        let document = reopened.document();
        assert!(document.waves[0].resolved_at.is_some());
        assert_eq!(document.wave_outbox.len(), 1);
        assert_eq!(document.wave_outbox[0].finished, 1);
        fs::remove_dir_all(root).unwrap();
    }
}
