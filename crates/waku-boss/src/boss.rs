//! Persistent Boss state, authorization, and compartment-aware file access.
//!
//! Domain operations live in child modules. The service owns the state lock
//! and commit path, including writes that also update the session store.

mod admission;
mod assignments;
mod blockers;
mod employee_lifecycle;
mod memory;

use admission::reconcile_waves;
use assignments::{reconcile_outcome_assignments, record_assignment_admission};
use employee_lifecycle::restart_interrupted;
use memory::PendingMemory;

pub use employee_lifecycle::EmployeeCompletion;
pub use memory::project_bucket_id;

#[path = "plan_contract.rs"]
mod plan_contract;

#[path = "sqlite_storage.rs"]
mod sqlite_storage;
#[path = "state_storage.rs"]
mod state_storage;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Weak;

use anyhow::{Context as _, anyhow, bail};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use uuid::Uuid;
#[cfg(test)]
use waku_protocol::boss::BossPersonaUpsert;
use waku_protocol::boss::{
    BossDeliverable, BossEmployee, BossFile, BossIdentity, BossOperation, BossOutcome, BossPersona,
    BossPlan, BossResourcePolicy, BossResult, BossState, EmployeeGoal, EmployeeLifecycle,
    PermissionOverrides, PersonaDefaultAction, PersonaDefaultInfo,
    PersonaDefaultNotice, PersonaDefaultNoticeEntry, PersonaDefaultProposal, PersonaDefaultRole,
    PersonaDefaultState, PersonaDefaultUndo, PersonaDefaultsState, PersonaPermissions, PlanActor,
    PlanItem, PlanItemInput, PlanItemState, PlanItemTransition, PlanOutcome, PlanTransition,
    SummonTicket, compose_persona_default, instruction_diff, shipped_persona_default,
    shipped_persona_prefix, shipped_persona_revision, shipped_persona_revisions,
};

pub use waku_protocol::boss::AssignmentFinish;

pub fn validate_browse_url(url: &str) -> anyhow::Result<()> {
    let parsed = url::Url::parse(url).context("invalid browser URL")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        bail!("browser URLs must use http or https");
    }
    Ok(())
}

const MAX_FILE_BYTES: usize = 256 * 1024;
/// A published deliverable is a snapshot the daemon stores on the
/// publisher's behalf — bounded so publishing a build tree or dataset by
/// mistake cannot fill the Boss data directory. Larger or living artifacts
/// publish with `reference`, keeping a live path instead of a copy.
const MAX_DELIVERABLE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DELIVERABLE_ENTRIES: usize = 10_000;
/// Recent user prompts the attachment evaluation sees at once.
const ROUTER_RECENT_PROMPTS: usize = 6;
/// A stored prompt's budget inside the router's eval state.
const ROUTER_PROMPT_CAP: usize = 300;

/// Temporary context for one request coordinator.
#[derive(Default)]
struct BossRouter {
    /// Recent user prompts, oldest first, for attachment continuity.
    recent_prompts: VecDeque<String>,
    /// Jev asked for the work digest on a prompt that could not take it
    /// (no steer support, or the turn already settled); the next outbound
    /// boss prompt prepends it instead.
    pending_context: bool,
}

/// `speak` bounds: an utterance is a handful of short fragments, so a
/// malformed or oversized request fails at the daemon rather than reaching
/// clients as a TTS spend.
const MAX_SPEECH_PARTS: usize = 8;
const MAX_SPEECH_PART_CHARS: usize = 160;
const MAX_SPEECH_TOTAL_CHARS: usize = 480;
/// A finalized planning session stays active this long before the daemon
/// archives it — the grace window in which the boss can still converse in
/// the planning context and ask questions about the design it now
/// implements. One hour matches the reuse window a finished employee gets,
/// so both managed lifetimes sweep on the same cadence. After the sweep
/// the session is a plain archived managed task; only its frozen plan
/// record marks what it was.
const PLANNING_GRACE_SECONDS: u64 = 60 * 60;

/// Serializes scripts so their dispatched operations have a defined order.
/// Each invocation creates a fresh Rhai scope.
#[derive(Default)]
struct BossEval;

struct LiveChatViewport {
    viewport: waku_protocol::boss_chat::ChatViewport,
    subscription: Option<Weak<()>>,
}

#[path = "chat_pages.rs"]
mod chat_pages;
#[path = "qa_reports.rs"]
mod qa_reports;

pub struct LiveChatInput {
    pub coordinator: Uuid,
    pub prompt: Uuid,
    pub request: Uuid,
    pub project: Option<Uuid>,
}

pub struct BossService {
    chat_changes: Mutex<chat_pages::Changes>,
    root: PathBuf,
    active: std::sync::atomic::AtomicBool,
    state: Mutex<BossState>,
    chat_viewport: Mutex<Option<LiveChatViewport>>,
    chat_delivery_lock: Mutex<()>,
    storage: state_storage::StateStorage,
    pub(crate) answer_queue: Mutex<Option<std::sync::mpsc::SyncSender<Uuid>>>,
    notifier: Mutex<Option<crate::TaskNotifier>>,
    operation_lock: Mutex<()>,
    finish_employee: Mutex<Option<crate::FinishEmployee>>,
    recover_employee: Mutex<Option<crate::RecoverEmployee>>,
    session_active: Mutex<Option<crate::SessionActive>>,
    session_busy: Mutex<Option<crate::SessionBusy>>,
    archive_sessions: Mutex<Option<crate::ArchiveSessions>>,
    interrupted: Mutex<Vec<Uuid>>,
    projects: Mutex<std::collections::HashMap<Uuid, PathBuf>>,
    injected: Mutex<std::collections::HashSet<Uuid>>,
    routers: Mutex<BTreeMap<Uuid, BossRouter>>,
    evals: Mutex<BossEval>,
    project_catalog: Mutex<Option<crate::ProjectCatalog>>,
    /// The PERSONA.md bytes each persona id last had `save` write — most
    /// updates touch employees, not personas, so unchanged files skip
    /// their write+fsync entirely.
    persona_writes: Mutex<std::collections::HashMap<Uuid, String>>,
    memory_proposals: Mutex<std::collections::HashMap<Option<Uuid>, PendingMemory>>,
}

impl BossService {
    /// A process-local empty service used when the Boss experiment is off.
    /// It deliberately does not inspect or create the Boss data directory.
    pub fn disabled(root: PathBuf) -> Self {
        Self::disabled_with_storage(root, Default::default())
    }

    /// A disabled coordinator that imports legacy data into the task database on activation.
    pub fn disabled_database(root: PathBuf, database: PathBuf) -> Self {
        Self::disabled_with_storage(root, state_storage::StateStorage::database(database))
    }

    fn disabled_with_storage(root: PathBuf, storage: state_storage::StateStorage) -> Self {
        Self {
            root,
            active: std::sync::atomic::AtomicBool::new(false),
            chat_changes: Default::default(),
            state: Mutex::new(disabled_state()),
            storage,
            chat_viewport: Mutex::new(None),
            chat_delivery_lock: Mutex::new(()),
            answer_queue: Mutex::new(None),
            notifier: Mutex::new(None),
            operation_lock: Mutex::new(()),
            finish_employee: Mutex::new(None),
            recover_employee: Mutex::new(None),
            session_active: Mutex::new(None),
            session_busy: Mutex::new(None),
            archive_sessions: Mutex::new(None),
            interrupted: Mutex::new(Vec::new()),
            projects: Mutex::new(std::collections::HashMap::new()),
            injected: Mutex::new(std::collections::HashSet::new()),
            routers: Mutex::new(BTreeMap::new()),
            evals: Mutex::new(BossEval::default()),
            project_catalog: Mutex::new(None),
            persona_writes: Mutex::new(std::collections::HashMap::new()),
            memory_proposals: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Load durable Boss data on the first enabled operation. A daemon that
    /// starts with the experiment off never reads or creates the Boss store.
    pub fn activate(&self) -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        if self.active.load(Ordering::Acquire) {
            return Ok(());
        }
        fs::create_dir_all(self.root.join("files/memory"))?;
        let mut state = self.storage.load(&self.root)?.unwrap_or_else(fresh_state);
        let now = waku_protocol::model::unix_time();
        assign_employee_numbers(&mut state)?;
        reconcile_identity_names(&mut state);
        reconcile_persona_defaults(&mut state);
        for employee in &mut state.employees {
            if employee.expired() && employee.expired_at.is_none() {
                employee.expired_at = Some(now);
            }
        }
        reconcile_waves(&mut state, now);
        reconcile_outcome_assignments(&mut state);
        crate::chains::reconcile(&mut state)?;
        *self.state.lock() = state;
        *self.interrupted.lock() = self
            .state
            .lock()
            .employees
            .iter()
            .filter(|entry| restart_interrupted(entry))
            .map(|entry| entry.session_id)
            .collect();
        self.migrate_plan_documents();
        self.sweep_deliverable_store(&self.state.lock());
        self.save(&self.state.lock())?;
        self.active.store(true, Ordering::Release);
        Ok(())
    }

    pub fn deactivate(&self) {
        use std::sync::atomic::Ordering;
        *self.state.lock() = disabled_state();
        self.interrupted.lock().clear();
        self.memory_proposals.lock().clear();
        self.projects.lock().clear();
        self.injected.lock().clear();
        self.routers.lock().clear();
        *self.evals.lock() = BossEval::default();
        self.persona_writes.lock().clear();
        self.storage.clear();
        self.active.store(false, Ordering::Release);
    }

    pub fn open(root: PathBuf) -> anyhow::Result<Self> {
        Self::open_with_storage(root, Default::default())
    }

    /// Open transactional Boss records in the same database as task history.
    /// Existing JSON and employee-history files are retained as import backups.
    pub fn open_database(root: PathBuf, database: PathBuf) -> anyhow::Result<Self> {
        Self::open_with_storage(root, state_storage::StateStorage::database(database))
    }

    fn open_with_storage(
        root: PathBuf,
        storage: state_storage::StateStorage,
    ) -> anyhow::Result<Self> {
        fs::create_dir_all(root.join("files/memory"))?;
        // Loading either the active document or referenced history fails
        // closed; missing history must never silently erase retired identities.
        let mut state = storage.load(&root)?.unwrap_or_else(fresh_state);
        for index in 0..state.employees.len() {
            if state.employees[index].job_title.is_empty() {
                state.employees[index].job_title = state.employees[index].identity.name.clone();
                let existing_names = state
                    .employees
                    .iter()
                    .enumerate()
                    .filter(|(other_index, _)| *other_index != index)
                    .map(|(_, employee)| employee.identity.name.as_str())
                    .chain(leadership_names(&state))
                    .collect::<Vec<_>>();
                let mut cursor = state.name_cursor;
                state.employees[index].identity.name =
                    employee_human_name(existing_names, &mut cursor);
                state.name_cursor = cursor;
            }
        }
        assign_employee_numbers(&mut state)?;
        reconcile_identity_names(&mut state);
        reconcile_persona_defaults(&mut state);
        // Older documents recorded only the expired flag, not when the
        // employee finished. Give those entries a full reuse window after
        // this version first sees them.
        let now = waku_protocol::model::unix_time();
        for employee in &mut state.employees {
            if employee.expired() && employee.expired_at.is_none() {
                employee.expired_at = Some(now);
            }
        }
        reconcile_waves(&mut state, now);
        reconcile_outcome_assignments(&mut state);
        crate::chains::reconcile(&mut state)?;
        let service = Self {
            root,
            active: std::sync::atomic::AtomicBool::new(true),
            interrupted: Mutex::new(
                state
                    .employees
                    .iter()
                    .filter(|entry| restart_interrupted(entry))
                    .map(|entry| entry.session_id)
                    .collect(),
            ),
            chat_changes: Default::default(),
            state: Mutex::new(state),
            storage,
            chat_viewport: Mutex::new(None),
            chat_delivery_lock: Mutex::new(()),
            answer_queue: Mutex::new(None),
            notifier: Mutex::new(None),
            operation_lock: Mutex::new(()),
            finish_employee: Mutex::new(None),
            recover_employee: Mutex::new(None),
            session_active: Mutex::new(None),
            session_busy: Mutex::new(None),
            archive_sessions: Mutex::new(None),
            projects: Mutex::new(std::collections::HashMap::new()),
            injected: Mutex::new(std::collections::HashSet::new()),
            routers: Mutex::new(BTreeMap::new()),
            evals: Mutex::new(BossEval::default()),
            project_catalog: Mutex::new(None),
            persona_writes: Mutex::new(std::collections::HashMap::new()),
            memory_proposals: Mutex::new(std::collections::HashMap::new()),
        };
        service.migrate_plan_documents();
        service.sweep_deliverable_store(&service.state.lock());
        service.save(&service.state.lock())?;
        Ok(service)
    }

    pub fn chat_reply_context(
        &self,
        target: waku_protocol::boss_chat::ReplyTarget,
    ) -> anyhow::Result<String> {
        chat_reply_context(&self.state.lock(), target)
    }

    pub fn accepted_chat_submission(
        &self,
        id: Uuid,
    ) -> Option<waku_protocol::boss_chat::AcceptedSubmission> {
        self.state
            .lock()
            .chat_submissions
            .iter()
            .find(|submission| submission.id == id)
            .cloned()
    }

    pub fn chat_event_has_no_appearance(&self, id: Uuid) -> bool {
        let state = self.state.lock();
        state.chat_timeline.cleared_card_ids.contains(&id)
            || (state.chat_events.iter().any(|event| event.id == id)
                && !state.chat_appearances.iter().any(|row| row.event_id == id))
    }

    pub fn document(&self) -> BossState {
        let mut state = self.state.lock().clone();
        state.chat_submissions.clear();
        state.refresh_employee_prompt_controls();
        state
    }

    pub(crate) fn active_instruction_pins_snapshot(
        &self,
    ) -> (Vec<waku_protocol::instruction_pins::InstructionPin>, bool) {
        use waku_protocol::instruction_pins::InstructionPinState;
        let state = self.state.lock();
        let pins = state.instruction_pins.iter()
            .filter(|pin| pin.state == InstructionPinState::Active)
            .cloned().collect();
        (pins, !state.instruction_pins.is_empty())
    }

    /// Whether any outcome records exist — the scheduler's cheap check
    /// before it pays for a reminder pass.
    pub fn has_outcomes(&self) -> bool {
        !self.state.lock().outcomes.is_empty()
    }

    /// Whether the canonical Employee base marker is recorded — queued
    /// tickets hold while the human's choice between ambiguous legacy
    /// candidates is still open.
    pub fn employee_base_resolved(&self) -> bool {
        self.state.lock().employee_persona_id.is_some()
    }

    /// The pair `BossOperation::Open` needs — identity plus chat session id —
    /// without cloning the whole document.
    pub fn identity_and_session(&self) -> (BossIdentity, Option<Uuid>) {
        let state = self.state.lock();
        (state.identity.clone(), state.session_id)
    }

    /// The service’s durable root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn set_session_id(&self, session_id: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            state.session_id = Some(session_id);
            Ok(())
        })
    }

    pub fn uses_database(&self) -> bool {
        self.storage.uses_database()
    }

    /// Commit the new chat identity together with the host's session rows.
    pub fn set_session_id_with(
        &self,
        id: Uuid,
        host: &mut dyn crate::SessionCommit,
    ) -> anyhow::Result<()> {
        self.update_with_session(
            |state| {
                state.session_id = Some(id);
                Ok(())
            },
            host,
        )
    }

    pub(crate) fn update_with_session(
        &self,
        change: impl FnOnce(&mut BossState) -> anyhow::Result<()>,
        host: &mut dyn crate::SessionCommit,
    ) -> anyhow::Result<()> {
        let mut state = self.state.lock();
        let mut next = state.clone();
        change(&mut next)?;
        crate::instruction_pins::reconcile(&mut next, waku_protocol::model::unix_time());
        if let Err(error) = self.storage.save_with(&mut next, host) {
            if let Some(conflict) = sqlite_storage::revision_conflict(&error) {
                eprintln!(
                    "Boss database changed under this host (expected revision {:?}, observed {:?}); reloading committed state",
                    conflict.expected, conflict.observed
                );
                self.reload_state(&mut state)?;
                drop(state);
                if let Some(notifier) = self.notifier.lock().clone() {
                    notifier();
                }
            }
            return Err(error);
        }
        self.chat_changes.lock().committed(&state, &next);
        *state = next;
        // The host holds its task-state lease until it publishes the matching
        // session projection, then calls notify_session_commit outside that lease.
        Ok(())
    }

    pub fn notify_session_commit(&self) {
        if let Some(notifier) = self.notifier.lock().clone() {
            notifier();
        }
    }

    pub fn clear_chat(&self) -> anyhow::Result<()> {
        let mut viewport = self.chat_viewport.lock();
        self.update(|state| {
            // Keep the requests and event IDs for in-flight work and replay
            // deduplication. Only appearances belong to the cleared timeline.
            state.chat_appearances.clear();
            let cleared = waku_protocol::model::Message::new(
                waku_protocol::model::MessageRole::System, "Boss session cleared.",
            );
            // Standalone cards have no routing event to deduplicate later retries.
            let mut cleared_card_ids = std::mem::take(&mut state.chat_timeline.cleared_card_ids);
            std::sync::Arc::make_mut(&mut cleared_card_ids).extend(
                state.chat_timeline.messages.values()
                    .filter(|message| message.notice.is_some())
                    .map(|message| message.id),
            );
            state.chat_timeline = waku_protocol::boss_chat::Timeline {
                cleared_card_ids,
                generation: state.chat_timeline.generation.checked_add(1)
                    .context("Boss Chat generation exhausted")?,
                cleared: Some(cleared),
                ..Default::default()
            };
            state.chat_read_position = None;
            Ok(())
        })?;
        *viewport = None;
        Ok(())
    }

    pub fn add_employee(&self, mut employee: BossEmployee) -> anyhow::Result<()> {
        let now = waku_protocol::model::unix_time();
        self.update(|state| {
            validate_employee_name(state, &employee.identity.name)?;
            state.next_sequence = state
                .next_sequence
                .checked_add(1)
                .context("employee sequence exhausted")?;
            employee.number = Some(state.next_sequence);
            state.employees.push(employee.clone());
            record_assignment_admission(state, &employee, now);
            Ok(())
        })
    }

    pub fn add_plan(&self, plan: BossPlan) -> anyhow::Result<()> {
        self.add_plan_from(plan, None)
    }

    pub fn add_plan_from(&self, plan: BossPlan, sender: Option<Uuid>) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(sender) = sender
                && let Some(request) = state.chat_requests.iter_mut()
                    .find(|request| request.coordinator_session == Some(sender))
            {
                request.planning_sessions.push(plan.session_id);
            }
            state.planning.push(plan);
            Ok(())
        })
    }

    pub fn set_workspace_transition(
        &self,
        session_id: Uuid,
        transitioning: bool,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let employee = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
                .ok_or_else(|| anyhow!("employee session is missing"))?;
            // Ticket-less queued records are legacy working employees,
            // as on the settle path; they hold no scheduler queue position.
            if transitioning
                && employee.lifecycle() == EmployeeLifecycle::Queued
                && employee.ticket.is_none()
            {
                employee.set_lifecycle(
                    EmployeeLifecycle::Working,
                    waku_protocol::model::unix_time(),
                );
            }
            if !transitioning && employee.lifecycle() != EmployeeLifecycle::Working {
                bail!("employee stopped while its workspace was changing");
            }
            if transitioning
                && (employee.lifecycle() != EmployeeLifecycle::Working
                    || employee.workspace_transition)
            {
                bail!("employee is not ready for a workspace move");
            }
            employee.workspace_transition = transitioning;
            Ok(())
        })
    }

    pub fn set_plan_finalized_at(&self, session_id: Uuid, at: u64) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(plan) = state
                .planning
                .iter_mut()
                .find(|plan| plan.session_id == session_id)
            {
                apply_plan_approval(plan, None, at)?;
            }
            Ok(())
        })
    }

    /// Plan documents moved out of `memory/` to `plans/` at the files
    /// root — they are work product, not memory. Move a legacy
    /// `memory/plans/` wholesale when `plans/` is absent, else merge the
    /// entries the new root lacks and leave name conflicts behind.
    fn migrate_plan_documents(&self) {
        let (Ok(legacy), Ok(plans)) = (
            self.file_path("memory/plans", false),
            self.file_path("plans", false),
        ) else {
            return;
        };
        if !legacy.is_dir() {
            return;
        }
        if !plans.exists() {
            let _ = fs::rename(&legacy, &plans);
            return;
        }
        move_missing_entries(&legacy, &plans);
        let _ = fs::remove_dir(&legacy);
    }

    pub fn set_task_notifier(&self, notifier: crate::TaskNotifier) {
        *self.notifier.lock() = Some(notifier);
    }

    /// Install the daemon callback without retaining the daemon itself.
    pub fn set_finish_employee(&self, finish: crate::FinishEmployee) {
        *self.finish_employee.lock() = Some(finish);
    }

    pub fn set_recover_employee(&self, recover: crate::RecoverEmployee) {
        *self.recover_employee.lock() = Some(recover);
    }

    pub fn set_session_active(&self, is_active: crate::SessionActive) {
        *self.session_active.lock() = Some(is_active);
    }

    pub fn set_session_busy(&self, is_busy: crate::SessionBusy) {
        *self.session_busy.lock() = Some(is_busy);
    }

    pub fn set_archive_sessions(&self, archive: crate::ArchiveSessions) {
        *self.archive_sessions.lock() = Some(archive);
    }

    /// Install the daemon's registered-project lookup without retaining the
    /// daemon itself. Used to resolve `--project` references in memory
    /// operations; absent, only an employee's own project resolves.
    pub fn set_project_catalog(&self, catalog: crate::ProjectCatalog) {
        *self.project_catalog.lock() = Some(catalog);
    }

    /// Serialize Boss chat prompts and cold starts with session publication.
    pub fn operation_guard(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.operation_lock.lock()
    }

    /// Bounded `operation_guard` for request paths that must fail fast
    /// instead of parking behind a wedged Boss operation until the
    /// client-side request timeout fires.
    pub fn try_operation_guard(
        &self,
        timeout: std::time::Duration,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        self.operation_lock.try_lock_for(timeout)
    }

    /// Serialize a host-side operation with Boss mutations.
    pub fn with_operation_lock<R>(&self, operation: impl FnOnce() -> R) -> R {
        let _guard = self.operation_lock.lock();
        operation()
    }

    pub fn is_boss(&self, session: Uuid) -> bool {
        self.state.lock().session_id == Some(session)
    }

    pub fn chat_delivery_guard(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.chat_delivery_lock.lock()
    }

    pub(crate) fn is_superseded_internal_report(&self, coordinator: Uuid, id: Uuid) -> bool {
        crate::boss_chat::superseded_internal_report(&self.state.lock(), coordinator, id)
    }

    pub fn chat_recovery_origin(&self, coordinator: Uuid, id: Uuid) -> Option<Uuid> {
        crate::boss_chat::recovery_origin(&self.state.lock(), coordinator, id)
    }

    pub fn chat_handoff_target(&self, handoff_id: Uuid) -> Option<Uuid> {
        crate::boss_chat::chat_handoff_target(&self.state.lock(), handoff_id)
    }

    pub fn is_chat_submission(&self, id: Uuid) -> bool {
        self.state.lock().chat_submissions.iter().any(|submission| submission.id == id)
    }

    pub fn chat_prompt_status(&self, id: Uuid) -> Option<waku_protocol::boss_chat::RequestStatus> {
        let state = self.state.lock();
        let request = state.chat_prompts.iter().find(|prompt| prompt.id == id)
            .and_then(|prompt| prompt.routing.request_id());
        state.chat_requests.iter().find(|row| {
            Some(row.id) == request || row.recovery_prompts.contains_key(&id)
        }).map(|row| row.status)
    }

    /// Save only the placement of newly visible coordinator items. Text stays
    /// in the running session until settlement. Retries can leave an unused
    /// placement, which has no published event and renders no transcript row.
    pub fn reserve_chat_answers(&self, answers: &[waku_protocol::boss_chat::Event]) -> anyhow::Result<()> {
        use waku_protocol::boss_chat::CoordinatorTurn;
        if answers.is_empty() {
            return Ok(());
        }
        let viewport = self.live_chat_viewport();
        let state = self.state.lock();
        let mut next = None;
        for answer in answers {
            let current = next.as_ref().unwrap_or(&*state);
            let Some(parent) = answer.parent_id else { continue };
            if current.chat_appearances.iter().rev().any(|row| row.id == answer.id)
                || !current.chat_timeline.messages.contains_key(&parent)
                || !current.chat_requests.iter().any(|request| {
                    request.id == answer.request_id && request.coordinator_session == answer.task_id
                        && request.coordinator_turn(parent) == Some(CoordinatorTurn::Pending)
                })
            {
                continue;
            }
            crate::boss_chat::place_event(next.get_or_insert_with(|| state.clone()), answer, viewport);
        }
        if let Some(next) = next {
            self.commit(state, next, false)?;
        }
        Ok(())
    }

    /// Only the coordinator's pending user inputs may produce live rows.
    /// Snapshot routing before reading task state to avoid nesting the two locks.
    pub fn live_chat_inputs(&self) -> Vec<LiveChatInput> {
        use waku_protocol::boss_chat::{CoordinatorTurn, RequestStatus};
        let state = self.state.lock();
        let mut inputs = Vec::new();
        for request in &state.chat_requests {
            let Some(coordinator) = request.coordinator_session else { continue };
            if !matches!(request.status, RequestStatus::Active | RequestStatus::Blocked) {
                continue;
            }
            for &id in request.coordinator_turns.keys() {
                if request.coordinator_turn(id) == Some(CoordinatorTurn::Pending)
                    && state.chat_timeline.messages.contains_key(&id)
                    && let Some(prompt) = state.chat_prompts.iter().find(|p| p.id == id)
                {
                    inputs.push(LiveChatInput {
                        coordinator,
                        prompt: id,
                        request: request.id,
                        project: prompt.project_id,
                    });
                }
            }
        }
        inputs
    }

    pub fn chat_coordinator_status(&self, session: Uuid) -> Option<waku_protocol::boss_chat::RequestStatus> {
        self.state.lock().chat_requests.iter()
            .find(|request| request.coordinator_session == Some(session))
            .map(|request| request.status)
    }

    pub fn chat_coordinator_project(&self, session: Uuid, input: Option<Uuid>) -> Option<Uuid> {
        let state = self.state.lock();
        let request = state.chat_requests.iter()
            .find(|request| request.coordinator_session == Some(session))?;
        let prompt_project = input.and_then(|id| {
            let origin = crate::boss_chat::recovery_origin(&state, session, id).unwrap_or(id);
            state.chat_prompts.iter().find(|prompt| prompt.id == origin)
                .and_then(|prompt| prompt.project_id)
        });
        prompt_project.or(request.project_id)
    }

    pub fn instruction_source_project(&self, message: Uuid) -> Option<Uuid> {
        self.state.lock().chat_prompts.iter()
            .find(|prompt| prompt.id == message)
            .and_then(|prompt| prompt.project_id)
    }

    pub fn is_chat_coordinator(&self, session: Uuid) -> bool {
        matches!(
            self.chat_coordinator_status(session),
            Some(waku_protocol::boss_chat::RequestStatus::Active | waku_protocol::boss_chat::RequestStatus::Blocked)
        )
    }

    pub fn is_counsel(&self, session: Uuid) -> bool {
        self.state.lock().counsel.session_id == Some(session)
    }

    /// The boss chat itself — a planning session is the same principal
    /// working in a dedicated session, so owner-level operations and the
    /// boss persona apply to both.
    pub fn is_boss_principal(&self, session: Uuid) -> bool {
        self.is_boss(session) || self.is_planning(session) || self.is_chat_coordinator(session)
    }

    /// Whether `session` carries Boss-level operation authority: the boss
    /// chat, its planning sessions, or a live employee whose summon
    /// explicitly granted it. The grant ends with the admission — expiry
    /// suspends it and re-admission clears it — so it never outlives the
    /// assignment it was summoned with. Human-only gates still require a
    /// callerless (client) call, and identity surfaces — workspaces,
    /// telemetry, prompt composition — keep `is_boss_principal`.
    pub fn has_boss_authority(&self, session: Uuid) -> bool {
        if self.is_boss_principal(session) {
            return true;
        }
        self.state.lock().employees.iter().any(|employee| {
            employee.session_id == session && employee.boss_authority && !employee.expired()
        })
    }

    /// Whether `caller` would pass `prepare_employee`'s summon-authority
    /// gate for `persona_id` right now: an active boss principal or
    /// boss-authority employee, or a live employee holding the summon
    /// grant under the same persona. Chain admission consults this so a
    /// supervisor id stranded by boss rotation or employee retirement
    /// falls back to the current boss session instead of failing at
    /// launch.
    pub fn can_summon_employees(&self, caller: Uuid, persona_id: Option<Uuid>) -> bool {
        let state = self.document();
        if self.is_planning(caller)
            && !self
                .session_active
                .lock()
                .clone()
                .map(|is_active| is_active(caller))
                .unwrap_or(true)
        {
            return false;
        }
        if self.has_boss_authority(caller) {
            return true;
        }
        let Ok(persona_id) = Self::resolve_employee_persona(&state, persona_id) else {
            return false;
        };
        state.employees.iter().any(|entry| {
            entry.session_id == caller
                && !entry.expired()
                && entry.permissions.summon_employees
                && entry.persona_id == persona_id
        })
    }

    pub fn is_employee(&self, session: Uuid) -> bool {
        self.state
            .lock()
            .employees
            .iter()
            .any(|employee| employee.session_id == session)
    }

    /// A planning session the boss opened — registered whether or not its
    /// plan has been finalized.
    pub fn is_planning(&self, session: Uuid) -> bool {
        self.state
            .lock()
            .planning
            .iter()
            .any(|plan| plan.session_id == session)
    }

    pub fn is_managed(&self, session: Uuid) -> bool {
        self.is_boss(session)
            || self.is_chat_coordinator(session)
            || self.is_counsel(session)
            || self.is_employee(session)
            || self.is_planning(session)
    }

    /// The planning record for a session, or for a plan file when the
    /// caller names the files-root-relative `plans/<name>.md`.
    pub fn plan(&self, session: Uuid) -> Option<BossPlan> {
        self.state
            .lock()
            .planning
            .iter()
            .find(|plan| plan.session_id == session)
            .cloned()
    }

    pub fn plan_for_file(&self, plan_file: &str) -> Option<BossPlan> {
        self.state
            .lock()
            .planning
            .iter()
            .find(|plan| plan.plan_file == plan_file)
            .cloned()
    }

    /// Capture the exact human-reviewed bytes at `now`. Approval and
    /// snapshot commit together; legacy reconfirmation preserves history.
    /// `items` seeds the work breakdown from the approved document's course of work —
    /// the declared list replaces whatever a session declared early, and
    /// the approval lands on the audit trail as the user's act.
    pub fn finalize_plan(
        &self,
        plan_file: &str,
        items: Option<Vec<String>>,
        now: u64,
        reviewed: &waku_protocol::boss::PlanReview,
    ) -> anyhow::Result<BossPlan> {
        self.capture_plan_revision(plan_file, items, now, reviewed)
    }

    /// Resolve a summon or `setPlan` `plan`+`item` tag to the link ids —
    /// or the reason the tag is invalid. Unknown plans and plans with a
    /// closed outcome fail, as do unknown items and items already done
    /// or dropped; a still-open draft plan tags fine.
    pub fn plan_assignment(
        &self,
        plan: &str,
        item: Option<Uuid>,
    ) -> anyhow::Result<(Uuid, Option<Uuid>)> {
        resolve_plan_assignment(&self.state.lock(), plan, item)
    }

    /// Re-tag an employee's plan and item links — the mutable half of the
    /// summon tag, applied through `control`'s `setPlan`. Each field is
    /// tri-state: `None` keeps the current link, `Some(None)` clears it,
    /// `Some(Some(_))` re-tags with the same validation a summon tag
    /// gets. Re-tagging the plan without restating the item drops the
    /// employee to the plan's unallocated list.
    pub fn set_employee_plan(
        &self,
        session_id: Uuid,
        plan: Option<Option<String>>,
        item: Option<Option<Uuid>>,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let plan_id = match &plan {
                Some(Some(reference)) => {
                    Some(Some(resolve_plan_assignment(state, reference, None)?.0))
                }
                Some(None) => Some(None),
                None => None,
            };
            let current = state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|entry| entry.session_id == session_id)
                .cloned()
                .ok_or_else(|| anyhow!("not a Boss employee"))?;
            let effective_plan = plan_id.unwrap_or(current.plan_id).or_else(|| {
                current.assignment.as_ref().and_then(|assignment| {
                    state
                        .outcomes
                        .iter()
                        .find(|outcome| outcome.id == assignment.outcome_id)
                        .and_then(|outcome| outcome.plan_id)
                })
            });
            let item_id = match item {
                Some(Some(item)) => {
                    let plan = effective_plan.ok_or_else(|| {
                        anyhow!("setPlan needs a plan before it can link an item")
                    })?;
                    resolve_plan_assignment(state, &plan.to_string(), Some(item))?.1
                }
                Some(None) => None,
                // A re-tag without a restated item clears the item link;
                // an untouched plan keeps whatever item it had.
                None if plan_id.is_some() => None,
                None => current.item_id,
            };
            let mut candidate = current.clone();
            candidate.plan_id = effective_plan;
            candidate.item_id = item_id;
            if current.plan_binding.is_some() && (!current.expired() || plan.is_none()) {
                // Same-plan item edits retain the accepted revision. A live
                // assignment cannot switch authority through bookkeeping.
                plan_contract::validate_binding(state, &candidate)?;
            } else {
                // Item bookkeeping cannot silently backfill a legacy or
                // newly required plan. Explicit plan selection is intake.
                if !current.expired() && plan.is_none() && effective_plan.is_some() {
                    plan_contract::validate_binding(state, &candidate)?;
                }
                candidate.plan_binding = plan_contract::select_binding(
                    state,
                    effective_plan.map(|id| id.to_string()).as_deref(),
                    current
                        .assignment
                        .as_ref()
                        .map(|assignment| assignment.outcome_id),
                    item_id,
                    current.assignment_kind,
                )?;
                candidate.plan_id = candidate
                    .plan_binding
                    .as_ref()
                    .map(|binding| binding.plan_id);
                plan_contract::validate_binding(state, &candidate)?;
            }
            let employee = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session_id)
                .or_else(|| {
                    std::sync::Arc::make_mut(&mut state.retired_employees)
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                })
                .expect("employee presence checked above");
            employee.plan_id = candidate.plan_id;
            employee.item_id = candidate.item_id;
            employee.plan_binding = candidate.plan_binding;
            Ok(())
        })
    }

    /// `updatePlanItems` — replace a plan's ordered work breakdown. An
    /// entry naming an existing item id renames and repositions it; an
    /// entry without one appends a new `toDo` item; an item the list
    /// omits is marked dropped — struck, audited, reopenable — rather
    /// than deleted, keeping "the plan said X, where did X go" answerable.
    pub fn update_plan_items(
        &self,
        caller: Option<Uuid>,
        reference: &str,
        items: Vec<PlanItemInput>,
    ) -> anyhow::Result<BossPlan> {
        self.require_owner(caller)?;
        let actor = self.plan_actor(caller);
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        self.update(|state| {
            let plan = plan_mut(state, reference)?;
            if plan.terminal() {
                bail!(
                    "plan {} is {}; reopen it to reshape its work",
                    plan.plan_file,
                    plan.outcome().label()
                );
            }
            let old = std::mem::take(&mut plan.items);
            let mut next = Vec::with_capacity(items.len());
            for input in &items {
                let title = input.title.trim();
                anyhow::ensure!(!title.is_empty(), "work item titles cannot be empty");
                match input.id {
                    Some(id) => {
                        let existing = old
                            .iter()
                            .find(|item| item.id == id)
                            .ok_or_else(|| anyhow!("unknown work item {id}"))?;
                        anyhow::ensure!(
                            !next.iter().any(|item: &PlanItem| item.id == id),
                            "work item {id} is listed twice"
                        );
                        next.push(PlanItem {
                            title: title.to_owned(),
                            ..existing.clone()
                        });
                    }
                    None => next.push(PlanItem {
                        id: Uuid::new_v4(),
                        title: title.to_owned(),
                        state: PlanItemState::ToDo,
                        history: Vec::new(),
                    }),
                }
            }
            let kept: std::collections::HashSet<Uuid> = next.iter().map(|item| item.id).collect();
            for mut item in old {
                if kept.contains(&item.id) {
                    continue;
                }
                if item.state != PlanItemState::Dropped {
                    item.state = PlanItemState::Dropped;
                    item.history.push(PlanItemTransition {
                        state: PlanItemState::Dropped,
                        at: now,
                        actor,
                    });
                }
                next.push(item);
            }
            plan.items = next;
            updated = Some(plan.clone());
            Ok(())
        })?;
        Ok(updated.unwrap())
    }

    /// `setPlanItemState` — check an item off, drop it, or reopen it to
    /// `toDo`. Each change lands on the item's audit trail.
    pub fn set_plan_item_state(
        &self,
        caller: Option<Uuid>,
        reference: &str,
        item: Uuid,
        item_state: PlanItemState,
    ) -> anyhow::Result<BossPlan> {
        self.require_owner(caller)?;
        let actor = self.plan_actor(caller);
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        self.update(|state| {
            let plan = plan_mut(state, reference)?;
            if plan.terminal() {
                bail!(
                    "plan {} is {}; reopen it to reshape its work",
                    plan.plan_file,
                    plan.outcome().label()
                );
            }
            let entry = plan
                .items
                .iter_mut()
                .find(|known| known.id == item)
                .ok_or_else(|| anyhow!("unknown work item {item}"))?;
            if entry.state != item_state {
                entry.state = item_state;
                entry.history.push(PlanItemTransition {
                    state: item_state,
                    at: now,
                    actor,
                });
            }
            updated = Some(plan.clone());
            Ok(())
        })?;
        Ok(updated.unwrap())
    }

    /// `setPlanOutcome` — the audited outcome lifecycle: `approved`
    /// plans close to `completed`/`abandoned`, and a closed plan reopens
    /// to `approved`. A draft has no outcome to set.
    pub fn set_plan_outcome(
        &self,
        caller: Option<Uuid>,
        reference: &str,
        outcome: PlanOutcome,
    ) -> anyhow::Result<BossPlan> {
        self.require_owner(caller)?;
        let actor = self.plan_actor(caller);
        let now = waku_protocol::model::unix_time();
        let mut updated = None;
        self.update(|state| {
            let plan = plan_mut(state, reference)?;
            if plan.finalized_at.is_none() {
                bail!(
                    "plan {} is still in planning; it has no outcome to set",
                    plan.plan_file
                );
            }
            let current = plan.outcome();
            if current == outcome {
                bail!("plan {} is already {}", plan.plan_file, outcome.label());
            }
            let allowed = matches!(
                (current, outcome),
                (
                    PlanOutcome::Approved,
                    PlanOutcome::Completed | PlanOutcome::Abandoned
                ) | (
                    PlanOutcome::Completed | PlanOutcome::Abandoned,
                    PlanOutcome::Approved,
                )
            );
            anyhow::ensure!(
                allowed,
                "plan {} is {}; reopen it before setting another outcome",
                plan.plan_file,
                current.label()
            );
            plan.outcome = Some(outcome);
            plan.history.push(PlanTransition {
                outcome,
                at: now,
                actor,
            });
            updated = Some(plan.clone());
            Ok(())
        })?;
        Ok(updated.unwrap())
    }

    /// Whether `path` — a files-root-relative Boss path — names a finalized
    /// plan document. Frozen plans reject writes; reads stay open.
    fn plan_file_frozen(&self, path: &str) -> bool {
        let normalized = normalize_plan_path(path);
        self.state
            .lock()
            .planning
            .iter()
            .any(|plan| plan.plan_file == normalized && plan.finalized_at.is_some())
    }

    /// Archive planning sessions whose post-finalization grace period has
    /// elapsed. Runs beside the hourly employee-retirement sweep: the grace
    /// window is the boss's last chance to converse in the planning context
    /// — the design's author can still answer questions — then the session
    /// becomes a plain archived managed task.
    pub fn archive_graced_plans(&self, now: u64) -> anyhow::Result<usize> {
        let due: Vec<Uuid> = self
            .state
            .lock()
            .planning
            .iter()
            .filter(|plan| {
                plan.finalized_at
                    .is_some_and(|at| at.saturating_add(PLANNING_GRACE_SECONDS) <= now)
            })
            .map(|plan| plan.session_id)
            .collect();
        if due.is_empty() {
            return Ok(0);
        }
        let Some(archive) = self.archive_sessions.lock().clone() else {
            return Ok(0);
        };
        if !archive(&due)? {
            return Ok(0);
        }
        Ok(due.len())
    }

    pub fn employee(&self, session: Uuid) -> Option<BossEmployee> {
        self.state
            .lock()
            .employees
            .iter()
            .find(|entry| entry.session_id == session)
            .cloned()
    }

    /// The record wherever it rests — the live roster or retirement.
    /// Reads that must see finished employees (worktree ownership) use
    /// this; live-only checks stay on `employee`.
    pub fn employee_including_retired(&self, session: Uuid) -> Option<BossEmployee> {
        let state = self.state.lock();
        state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .find(|entry| entry.session_id == session)
            .cloned()
    }

    pub fn require_active(&self, session: Uuid) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.state.lock().chat_requests.iter().any(|request| {
                request.status == waku_protocol::boss_chat::RequestStatus::Cancelled
                    && (request.coordinator_session == Some(session)
                        || request.employees.contains(&session))
            }),
            "Boss Chat request was cancelled"
        );
        if self
            .employee(session)
            .is_some_and(|entry| entry.workspace_transition)
        {
            bail!("employee is switching workspace; try again after the move");
        }
        if self.interrupted.lock().contains(&session) {
            bail!("employee was interrupted by daemon restart; summon a new employee");
        }
        match self.employee(session).map(|entry| entry.lifecycle()) {
            Some(EmployeeLifecycle::Finishing) => {
                bail!("employee is finishing; try again or summon a fresh employee")
            }
            Some(EmployeeLifecycle::Expired) => {
                bail!(
                    "employee has expired; prompt or steer can resume it, or summon a new employee"
                );
            }
            _ => Ok(()),
        }
    }

    pub fn require_control(&self, caller: Option<Uuid>, target: Uuid) -> anyhow::Result<()> {
        let employee = self
            .employee(target)
            .or_else(|| {
                self.state
                    .lock()
                    .retired_employees
                    .iter()
                    .find(|entry| entry.session_id == target)
                    .cloned()
            })
            .ok_or_else(|| anyhow!("not a Boss employee"))?;
        if caller.is_some_and(|caller| {
            !self.has_boss_authority(caller) && employee.supervisor_id != caller
        }) {
            bail!("only the boss or this employee's supervisor can control it");
        }
        if let Some(caller) = caller {
            self.require_active(caller)?;
        }
        Ok(())
    }

    /// Resolve only visible records, including retained employees. A handle
    /// with a stale name must never address a different employee silently.
    pub fn inspect_employee(
        &self,
        caller: Option<Uuid>,
        selector: &str,
    ) -> anyhow::Result<BossEmployee> {
        let owner = caller.is_none_or(|id| self.has_boss_authority(id));
        let state = self.state.lock();
        let mut visible = state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .filter(|e| owner || caller == Some(e.session_id) || caller == Some(e.supervisor_id));
        if let Ok(id) = Uuid::parse_str(selector) {
            return visible
                .find(|e| e.session_id == id)
                .cloned()
                .context("employee unavailable");
        }
        let (name, digits) = selector.rsplit_once('#').unwrap_or(("", selector));
        let number = digits
            .parse::<u64>()
            .context("use an employee UUID, number or Name#number from boss roster")?;
        let mut matching = visible.filter(|e| e.number == Some(number));
        let employee = matching.next().context("employee number unavailable")?;
        anyhow::ensure!(
            matching.next().is_none(),
            "ambiguous employee number, use UUID"
        );
        anyhow::ensure!(
            name.is_empty() || employee.identity.name.eq_ignore_ascii_case(name),
            "employee name no longer matches, refresh boss roster"
        );
        Ok(employee.clone())
    }

    pub fn authorize_transcript(&self, caller: Option<Uuid>, target: Uuid) -> anyhow::Result<()> {
        let Some(caller) = caller else {
            return Ok(());
        };
        if caller == target || self.is_counsel(caller) || self.has_boss_authority(caller) {
            return Ok(());
        }
        let state = self.document();
        let mut current = target;
        for _ in 0..state.employees.len() {
            let Some(employee) = state
                .employees
                .iter()
                .find(|entry| entry.session_id == current)
            else {
                break;
            };
            if employee.supervisor_id == caller {
                return Ok(());
            }
            current = employee.supervisor_id;
        }
        bail!("persona does not grant access to this transcript")
    }

    /// Resolve a summon or control persona selection to the employee's
    /// custom role. `None` — and an explicit canonical Employee — select
    /// the shared base alone; the canonical Boss persona can never be an
    /// employee role, and an unknown id is an assignment error rather
    /// than a silent substitution.
    pub fn resolve_employee_persona(
        state: &BossState,
        persona_id: Option<Uuid>,
    ) -> anyhow::Result<Uuid> {
        let base = state.employee_persona_id.ok_or_else(|| {
            anyhow!(
                "the Employee base persona is unresolved — several saved personas could be the \
                 default, so employees cannot dispatch until the human chooses the base in \
                 Settings → Boss → Personas"
            )
        })?;
        let persona_id = persona_id.unwrap_or(base);
        if persona_id == state.persona_id {
            bail!("the Boss persona cannot be assigned to an employee");
        }
        if !state
            .personas
            .iter()
            .any(|persona| persona.id == persona_id)
        {
            bail!("unknown persona");
        }
        Ok(persona_id)
    }

    /// Whether an employee's assigned role still resolves — prompts and
    /// resumes gate on this so a missing custom role reports an error
    /// instead of silently resuming as generic Employee.
    pub fn ensure_employee_role(&self, session: Uuid) -> anyhow::Result<()> {
        let state = self.document();
        let Some(employee) = state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .find(|entry| entry.session_id == session)
        else {
            return Ok(());
        };
        Self::resolve_employee_persona(&state, Some(employee.persona_id))
            .map(|_| ())
            .map_err(|error| {
                if state.employee_persona_id.is_none() {
                    // An unresolved base is the human's pending choice,
                    // not a role problem setPersona can fix.
                    anyhow!(
                        "employee {} cannot resume — {error:#}",
                        employee.identity.name
                    )
                } else {
                    anyhow!(
                        "employee {}'s assigned persona cannot be applied ({error:#}) — \
                         set a replacement role with `control` `setPersona` or leave the \
                         base only",
                        employee.identity.name
                    )
                }
            })
    }

    /// Persist purpose only; classification must not change the runtime or lifecycle.
    pub fn set_employee_purpose(
        &self,
        session: Uuid,
        purpose: waku_protocol::boss::EmployeePurpose,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let employee = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .or_else(|| {
                    std::sync::Arc::make_mut(&mut state.retired_employees)
                        .iter_mut()
                        .find(|entry| entry.session_id == session)
                })
                .ok_or_else(|| anyhow!("unknown employee"))?;
            employee.purpose = Some(purpose);
            Ok(())
        })
    }

    /// Replace an employee's custom role — the deliberate resolution for
    /// an unavailable assignment persona. Grants, pinned documents, and
    /// the icon stay exactly as assigned; only the composed instructions
    /// change, on the employee's next turn.
    pub fn set_employee_persona(
        &self,
        session: Uuid,
        persona_id: Option<Uuid>,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let resolved = Self::resolve_employee_persona(state, persona_id)
                .map_err(|error| anyhow::anyhow!("{error:#}"))?;
            let employee = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .or_else(|| {
                    std::sync::Arc::make_mut(&mut state.retired_employees)
                        .iter_mut()
                        .find(|entry| entry.session_id == session)
                })
                .ok_or_else(|| anyhow!("unknown employee"))?;
            employee.persona_id = resolved;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_employee(
        &self,
        caller: Uuid,
        persona_id: Option<Uuid>,
        job_title: String,
        overrides: Option<PermissionOverrides>,
        boss_authority: bool,
        work_goal: EmployeeGoal,
        icon: Option<waku_protocol::custom_commands::CustomCommandIcon>,
    ) -> anyhow::Result<BossEmployee> {
        validate_name(&job_title)?;
        let state = self.document();
        let persona_id = Self::resolve_employee_persona(&state, persona_id)?;
        let persona = state
            .personas
            .iter()
            .find(|persona| persona.id == persona_id)
            .ok_or_else(|| anyhow!("unknown persona"))?;
        self.validate_bucket_ids(&persona.permissions.bucket_ids)?;
        // Boss authority is a summon-time grant issued by the boss or a
        // human alone — an employee caller, even one holding the grant
        // itself, cannot mint it for a new employee.
        if boss_authority && !self.is_boss_principal(caller) {
            bail!("only the boss or a human can grant an employee Boss authority");
        }
        // Summon overrides the persona default; either explicit choice is
        // copied onto the record — a snapshot the client renders directly,
        // untouched by later persona edits. `None` leaves the title
        // heuristic in charge.
        let icon = icon.or(persona.icon);
        if icon.is_some_and(|icon| !icon.is_employee_icon()) {
            bail!("icon is not in the employee icon set");
        }
        let mut permissions = persona.permissions.clone();
        let mut pinned_files = persona.pinned_files.clone();
        if let Some(overrides) = &overrides {
            self.validate_bucket_ids(overrides.bucket_ids.as_deref().unwrap_or(&[]))?;
            overrides.apply_to(&mut permissions);
        }
        if self.is_planning(caller)
            && !self
                .session_active
                .lock()
                .clone()
                .map(|is_active| is_active(caller))
                .unwrap_or(true)
        {
            // Grace is over — an archived planning session is a plain
            // managed task and cannot summon any more.
            bail!("this planning session is archived");
        }
        if !self.has_boss_authority(caller) {
            let parent = state
                .employees
                .iter()
                .find(|entry| entry.session_id == caller)
                .ok_or_else(|| {
                    anyhow!("only the boss or a permitted employee can summon employees")
                })?;
            if parent.expired() || !parent.permissions.summon_employees {
                bail!("this persona cannot summon employees");
            }
            if parent.persona_id != persona_id {
                bail!("employees inherit their supervisor's boss-assigned persona");
            }
            permissions.clamp_within(&parent.permissions);
            pinned_files.retain(|path| self.authorize_file(Some(caller), path, false).is_ok());
        }
        let id = Uuid::new_v4();
        let mut name = String::new();
        self.update(|state| {
            let mut cursor = state.name_cursor;
            name = employee_human_name(
                state
                    .employees
                    .iter()
                    .map(|employee| employee.identity.name.as_str())
                    .chain(leadership_names(state)),
                &mut cursor,
            );
            state.name_cursor = cursor;
            Ok(())
        })?;
        Ok(BossEmployee {
            number: None,
            controller_id: None,
            purpose: None,
            assignment_kind: Default::default(),
            plan_binding: None,
            plan_readiness: None,
            plan_blockers: Vec::new(),
            session_id: id,
            supervisor_id: caller,
            identity: BossIdentity {
                id,
                name,
                avatar_seed: id.to_string(),
                avatar_style: state.identity.avatar_style,
            },
            job_title: job_title.trim().to_owned(),
            persona_id,
            work_goal,
            created_at: Some(waku_protocol::model::unix_time()),
            icon,
            permissions,
            boss_authority,
            pinned_files,
            workspace_transition: false,
            expired_at: None,
            retired_at: None,
            needs_attention: false,
            attention_viewed_at: None,
            blocker: None,
            blocker_event_id: None,
            cancelled: false,
            expiry: None,
            state: EmployeeLifecycle::Queued.into(),
            ticket: None,
            queued_at: None,
            request_id: None,
            request_fingerprint: None,
            plan_id: None,
            item_id: None,
            assignment: None,
        })
    }

    /// Keep a live employee's ticket in step with an in-place reconfigure
    /// — a later resume replays the ticket, so its stored selection must
    /// be the one the session now runs. Ticketless records have nothing
    /// to update.
    pub fn update_employee_ticket(
        &self,
        session: Uuid,
        change: impl FnOnce(&mut SummonTicket),
    ) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(ticket) = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session)
                .and_then(|entry| entry.ticket.as_mut())
            {
                let approval = ticket.local_write_approved;
                change(ticket);
                if approval != ticket.local_write_approved {
                    crate::boss_chat::reconcile_chat_employee(state, session)?;
                }
            }
            Ok(())
        })
    }

    /// Apply per-field grant overrides to an employee's persisted record —
    /// each `Some` replaces that grant. An employee supervisor's edits stay
    /// clamped to its own permissions; the boss and human callers are not.
    /// Memory and delegation grants take effect immediately, while MCP
    /// server and Computer Use changes wait for the employee's next launch.
    pub fn set_employee_permissions(
        &self,
        caller: Option<Uuid>,
        session_id: Uuid,
        overrides: PermissionOverrides,
    ) -> anyhow::Result<()> {
        self.validate_bucket_ids(overrides.bucket_ids.as_deref().unwrap_or(&[]))?;
        let ceiling = match caller {
            Some(caller) if !self.has_boss_authority(caller) => Some(
                self.employee(caller)
                    .ok_or_else(|| anyhow!("this task is not a Boss employee"))?
                    .permissions,
            ),
            _ => None,
        };
        self.update(|state| {
            let employee = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session_id)
                .ok_or_else(|| anyhow!("unknown employee"))?;
            overrides.apply_to(&mut employee.permissions);
            if let Some(ceiling) = &ceiling {
                employee.permissions.clamp_within(ceiling);
            }
            Ok(())
        })
    }

    /// Retitle an employee's persisted record — a `steer` that redirects
    /// the assignment carries the new label. Bookkeeping only: the change
    /// queues no prompt, wakes nothing, and writes no transcript entry.
    /// Retired records update too so a resurrecting steer still relabels
    /// the job it revives.
    pub fn set_employee_job_title(&self, session_id: Uuid, job_title: &str) -> anyhow::Result<()> {
        validate_name(job_title)?;
        self.update(|state| {
            let employee = state
                .employees
                .iter_mut()
                .find(|entry| entry.session_id == session_id)
                .or_else(|| {
                    std::sync::Arc::make_mut(&mut state.retired_employees)
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                })
                .ok_or_else(|| anyhow!("not a Boss employee"))?;
            employee.job_title = job_title.trim().to_owned();
            Ok(())
        })
    }

    /// Bucket ids the memory engine already knows — read-only, so a grant
    /// check never materializes a bucket as a side effect.
    pub fn known_bucket_ids(&self) -> anyhow::Result<Vec<String>> {
        Ok(
            waku_memory_engine::buckets::BucketStore::open(self.root.join("files/memory-engine"))?
                .list_buckets()?
                .into_iter()
                .map(|bucket| bucket.id)
                .collect(),
        )
    }

    pub fn validate_bucket_ids(&self, buckets: &[String]) -> anyhow::Result<()> {
        let known =
            waku_memory_engine::buckets::BucketStore::open(self.root.join("files/memory-engine"))?
                .list_buckets()?
                .into_iter()
                .map(|bucket| bucket.id)
                .collect::<std::collections::HashSet<_>>();
        for bucket in buckets {
            anyhow::ensure!(known.contains(bucket), "unknown memory bucket {bucket}");
        }
        Ok(())
    }

    pub fn owned_workspace(&self) -> anyhow::Result<PathBuf> {
        let path = self.root.join("workspace");
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    pub fn workspace(&self, session: Uuid) -> anyhow::Result<PathBuf> {
        let path = if self.plan(session).is_some() {
            // Providers that edit `plans/...` directly must reach the same
            // store as Boss readFile/writeFile, independent of project cwd.
            self.root.join("files")
        } else if self.is_boss_principal(session) {
            return self.owned_workspace();
        } else {
            self.root.join("workspaces").join(session.to_string())
        };
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// The same validated files-root path used by Boss readFile/writeFile.
    pub fn plan_document_path(&self, plan_file: &str) -> anyhow::Result<PathBuf> {
        self.file_path(&normalize_plan_file(plan_file)?, false)
    }

    pub fn plan_file_context(&self, plan_file: &str) -> anyhow::Result<String> {
        let relative = normalize_plan_file(plan_file)?;
        let absolute = self.plan_document_path(&relative)?;
        Ok(format!(
            "Plan storage: `{relative}` is relative to the Boss files root, at `{}`. Read and edit it only through `goddard-agent boss` readFile/writeFile with path `{relative}`, never through project-relative filesystem writes. For publishDeliverable use the absolute stored path `{}`.",
            absolute.display(),
            absolute.display(),
        ))
    }

    /// The registered plan whose document `target` is, under any spelling
    /// of its absolute path — a planning session publishes its own
    /// `plans/<name>.md`, and that snapshot belongs to the planning flow
    /// rather than the deliverables listings.
    fn plan_document_owner(&self, state: &BossState, target: &Path) -> Option<Uuid> {
        let target = fs::canonicalize(target).ok()?;
        state.planning.iter().find_map(|plan| {
            let document = self.plan_document_path(&plan.plan_file).ok()?;
            (fs::canonicalize(document).ok()? == target).then_some(plan.id)
        })
    }

    pub fn set_project_context(&self, session: Uuid, path: PathBuf) {
        // Recover only this session's registered document. Keep the project
        // original intact, and never replace a document already in Boss files.
        if let Some(plan) = self.plan(session) {
            let recover = || -> anyhow::Result<()> {
                let target = self.plan_document_path(&plan.plan_file)?;
                if target.exists() {
                    return Ok(());
                }
                let relative = normalize_plan_file(&plan.plan_file)?;
                let legacy_root = if path.join(&relative).exists() {
                    path.clone()
                } else {
                    self.root.join("workspace")
                };
                let source = legacy_root.join(relative);
                if !source.exists() {
                    return Ok(());
                }
                let project = fs::canonicalize(legacy_root)?;
                let source = fs::canonicalize(source)?;
                anyhow::ensure!(
                    source.starts_with(project),
                    "legacy plan escapes its project"
                );
                anyhow::ensure!(
                    fs::metadata(&source)?.len() <= MAX_FILE_BYTES as u64,
                    "legacy plan is too large"
                );
                let content = fs::read(source)?;
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                // Publish the complete copy without replacing a concurrent
                // Boss write. The temporary file lives on the target volume.
                let temporary = target.with_extension(format!("recover-{}", Uuid::new_v4()));
                atomic_write(&temporary, &content)?;
                let linked = fs::hard_link(&temporary, &target);
                let _ = fs::remove_file(&temporary);
                match linked {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(error) => Err(error.into()),
                }
            };
            if let Err(error) = recover() {
                eprintln!("could not recover legacy plan {}: {error}", plan.plan_file);
            }
        }
        self.projects.lock().insert(session, path);
    }

    pub fn reset_context(&self, session: Uuid) {
        self.injected.lock().remove(&session);
    }

    /// Reclaim settled requests as new coordinators arrive. Blocked requests
    /// can still resume with a deferred digest after a human decision.
    fn router_entry(&self, session: Uuid) -> parking_lot::MappedMutexGuard<'_, BossRouter> {
        use waku_protocol::boss_chat::RequestStatus;

        let state = self.state.lock();
        let mut routers = self.routers.lock();
        if !routers.is_empty() && !routers.contains_key(&session) {
            let active: HashSet<_> = state
                .chat_requests
                .iter()
                .filter(|request| {
                    matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
                })
                .filter_map(|request| request.coordinator_session)
                .collect();
            routers.retain(|id, _| active.contains(id));
        }
        parking_lot::MutexGuard::map(routers, |entries| entries.entry(session).or_default())
    }

    /// Remember a user prompt for the attachment question's continuity.
    pub fn router_note_prompt(&self, session: Uuid, prompt: &str) {
        let mut router = self.router_entry(session);
        router
            .recent_prompts
            .push_back(waku_protocol::model::truncate_chars(
                prompt,
                ROUTER_PROMPT_CAP,
            ));
        while router.recent_prompts.len() > ROUTER_RECENT_PROMPTS {
            router.recent_prompts.pop_front();
        }
    }

    /// Recent prompts the next attachment evaluation judges against.
    pub fn router_snapshot(&self, session: Uuid) -> Vec<String> {
        self.routers
            .lock()
            .get(&session)
            .map(|router| router.recent_prompts.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Defer an attachment the just-prompted turn could not take; the next
    /// outbound boss prompt prepends the digest instead.
    pub fn router_defer_context(&self, session: Uuid) {
        self.router_entry(session).pending_context = true;
    }

    /// Consume the deferred-attachment flag — one prompt carries it, never
    /// more.
    pub fn router_take_pending(&self, session: Uuid) -> bool {
        self.routers
            .lock()
            .get_mut(&session)
            .is_some_and(|router| std::mem::take(&mut router.pending_context))
    }

    /// Deliver the consolidated persona-defaults notice into the boss's
    /// next natural turn — prefixed to the prompt being sent, marked
    /// delivered at composition, and never delivered to employees or
    /// planning sessions. It neither starts a turn nor repeats once
    /// delivered; entries from the review-gated model may persist for
    /// the settings surface.
    fn prepend_persona_default_notice(&self, session: Uuid, prompt: String) -> String {
        if !self.is_boss(session) && !self.is_chat_coordinator(session) {
            return prompt;
        }
        let pending = self
            .state
            .lock()
            .persona_default_notice
            .clone()
            .filter(|notice| !notice.delivered);
        let Some(notice) = pending else {
            return prompt;
        };
        let text = persona_default_notice_text(&notice);
        if let Err(error) = self.update(|state| {
            if let Some(notice) = &mut state.persona_default_notice
                && !notice.delivered
            {
                notice.delivered = true;
                // Reported adoptions drop at delivery; entries written
                // by the review-gated model stay discoverable in
                // settings until the reconciler resolves them.
                notice.updates.retain(|update| !update.adopted);
                if notice.updates.is_empty() {
                    state.persona_default_notice = None;
                }
            }
            Ok(())
        }) {
            eprintln!("could not mark persona default notice delivered: {error:#}");
        }
        format!("<boss-persona-notice>\n{text}\n</boss-persona-notice>\n\n{prompt}")
    }

    pub fn prompt_with_context(&self, session: Uuid, prompt: String) -> String {
        if self.is_counsel(session) {
            return self.counsel_prompt(prompt);
        }
        let prompt = self.prepend_persona_default_notice(session, prompt);
        if !self.is_managed(session) || !self.injected.lock().insert(session) {
            return prompt;
        }
        self.persona_context(session, prompt)
    }

    /// Render authoritative instructions without consuming injection or delivery state.
    pub fn canonical_boss_instructions(&self, session: Uuid) -> anyhow::Result<String> {
        anyhow::ensure!(self.is_boss_principal(session), "not a Boss principal");
        let instructions = self.persona_context(session, String::new());
        anyhow::ensure!(!instructions.is_empty(), "Boss instructions unavailable");
        Ok(instructions)
    }

    fn persona_context(&self, session: Uuid, prompt: String) -> String {
        let state = self.document();
        let employee = state
            .employees
            .iter()
            .find(|entry| entry.session_id == session);
        let persona_id = employee
            .map(|entry| entry.persona_id)
            .unwrap_or(state.persona_id);
        let persona = state.personas.iter().find(|entry| entry.id == persona_id);
        if employee.is_none() && persona.is_none() {
            return prompt;
        }
        // An employee composes the canonical Employee base exactly once,
        // then its optional custom role — identity decides dedup, so an
        // explicit Employee selection, a renamed base, and a custom
        // persona also named "Employee" all compose correctly.
        let instructions = if let Some(employee) = employee {
            let base = state
                .employee_persona_id
                .and_then(|id| state.personas.iter().find(|entry| entry.id == id));
            let custom = state
                .personas
                .iter()
                .find(|entry| entry.id == employee.persona_id)
                .filter(|entry| {
                    Some(entry.id) != state.employee_persona_id && entry.id != state.persona_id
                });
            match (base, custom) {
                (Some(base), Some(custom)) if !custom.markdown.trim().is_empty() => {
                    format!(
                        "{}\n\nAdditional role — {}:\n\n{}",
                        base.markdown, custom.name, custom.markdown
                    )
                }
                (Some(base), _) => {
                    let mut text = base.markdown.clone();
                    if employee.persona_id == state.persona_id {
                        text.push_str(
                            "\n\nThis employee's assigned role is the Boss persona, which \
                             cannot apply to an employee — work from the shared Employee \
                             responsibilities and report the role problem to your supervisor.",
                        );
                    } else if Some(employee.persona_id) != state.employee_persona_id {
                        text.push_str(&format!(
                            "\n\nThis employee's assigned custom role ({}) is unavailable — \
                             work from the shared Employee responsibilities and report the \
                             missing role to your supervisor.",
                            employee.persona_id
                        ));
                    }
                    text
                }
                // The base is unrestorable only on documents that predate
                // the seeded defaults — keep the legacy role as the whole
                // persona rather than composing nothing.
                (None, Some(custom)) => custom.markdown.clone(),
                (None, None) => return prompt,
            }
        } else {
            persona
                .map(|persona| persona.markdown.clone())
                .unwrap_or_default()
        };
        let authority = employee.map(|employee| {
            match employee.assignment_kind {
                waku_protocol::boss::PlanAssignmentKind::Research => {
                    "\nAssignment: Research only — shared drafts are research material, never implementation authority.".to_owned()
                }
                waku_protocol::boss::PlanAssignmentKind::Implementation => employee.plan_binding.as_ref()
                    .map(|binding| format!("\nAssignment: Implementation bound to plan {} owned by {}, approved revision {}, digest {}. This authority stays fixed for this assignment.",
                        binding.plan_id, binding.owner_id,
                        binding.revision_id.map(|id| id.to_string()).unwrap_or_default(),
                        binding.content_digest.as_deref().unwrap_or_default()))
                    .unwrap_or_default(),
            }
        }).unwrap_or_default();
        let role = if let Some(employee) = employee {
            let finish = match employee.work_goal {
                EmployeeGoal::Assistant if employee.has_full_access() => {
                    "Answer the human's request in your final response. Your answer appears in Boss Chat. \
                     Your supervisor granted Full access, so Codex can run commands without sandbox or approval prompts. \
                     Use that access only to investigate and answer the request. Do not implement changes, modify files, \
                     delegate, or use ungranted capabilities. If a restriction blocks the answer, identify the restriction \
                     and tell the human what they can do."
                }
                EmployeeGoal::Assistant => {
                    "Answer the human's request in your final response. Work read-only. Your answer appears in Boss chat. \
                     Use the goddard_workspace inspect tool to read, list, and search the assigned worktree or inspect Git status and diff. \
                     The tool accepts type read, files, grep, status, or diff. Its paths are relative to the assigned worktree. \
                     Use this tool when a request mentions a goddard-agent workspace command. \
                     Do not run shell commands to inspect the workspace. This rule takes precedence over shell instructions \
                     in personas, repository files, and assignments. If no available command can do what you need, \
                     identify the Ask restriction in your answer and explain that the human can send a new request \
                     with Full access if broader command access is needed. For independent restrictions, explain any \
                     available action without suggesting an access change will lift the restriction."
                }
                EmployeeGoal::Actor => {
                    "Advance your assigned outcome. Record substantive results and failures in your final response. Keep routine coordination in the employee transcript. Report actionable blockers that require supervisor or human intervention."
                }
            };
            let boss_authority = if employee.boss_authority {
                " Your summon also granted Boss authority for this assignment: Boss-authorized operations accept your credential — summoning, employee control, transcripts, files, personas, memory buckets, chains, and project settings — while human-only actions still refuse it. You cannot pass the grant to another employee, and it ends when this assignment does."
            } else {
                ""
            };
            format!(
                "You are employee {}, whose job title is {}. Your supervisor is task {}. Your persona instructions above are the canonical Employee base — plus your assigned role when one follows — and they stay authoritative every turn; the daemon re-injects them when they change. Use named memory buckets explicitly through `goddard-agent memory`; omit the bucket to use your assigned project bucket. You can read and record only in buckets granted to you and your assigned project bucket. Bucket access does not preload its contents. Use `goddard-agent boss file read PATH` to read pinned documents and `goddard-agent boss transcript EMPLOYEE_ID` to retrieve employee transcripts. Native subagents are not Boss employees: delegate only with `goddard-agent boss act`, and only when permitted. Your grants are {}.{boss_authority} Pinned documents: {}. Finish this bounded job, return your results, and expire. {finish} Do not prompt or steer the Boss or your supervisor during a turn. Your only channels to them are report-blocker for actionable blockers and your normal turn-end/final report for results. Only when you cannot proceed without supervisor or human action — permission denials, missing external state, destructive ambiguity, or genuine product-intent questions after checking repository conventions — report a blocker with `goddard-agent boss report-blocker --text 'what needs attention'`: the report interrupts your supervisor's running work when it can and makes your finish deliver a full report instead of expiring silently. Fix recoverable check failures yourself, including wrong flags, missing dependencies, and flaky retries. Put substantial reports and text artifacts in your transcript, with a concise self-contained final summary pointing to the relevant turn; the supervisor can retrieve the full transcript after expiry with `goddard-agent boss transcript EMPLOYEE_ID --turn N`. Do not rely on workspace-only file paths after cleanup. Publish a requested user-facing artifact from your workspace with `goddard-agent boss deliverable publish ABSOLUTE_PATH --name 'Descriptive title'` — the daemon stores a copy that survives workspace cleanup; write requested Markdown documents in plain language with a descriptive title, purpose, context, useful headings, and recommendations.",
                employee.identity.name,
                employee.job_title,
                employee.supervisor_id,
                serde_json::to_string(&employee.permissions).unwrap_or_default(),
                pinned_paths(employee.pinned_files.as_slice())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        } else {
            format!(
                "You are {}, the boss for this daemon. Your persona instructions above are the canonical Boss default; they stay authoritative every turn and the daemon re-injects them when they change. When you need to discover capabilities or correct usage, call `goddard-agent boss --help` first. It gives the complete Boss guide and relevant companion operations in one call. Use a command's `--schema` only when you need its precise machine contract, or `goddard-agent boss --schema` for the complete contract. Invoke operations using command paths, positionals, and flags; do not pass a whole-operation JSON payload. JSON is for documented structured inputs and outputs. Follow the actual installed CLI syntax; capability documentation does not override role limits, human authorization, or workflow policy. This is demand-driven, not a mandatory call every turn: use already-known correct commands immediately and dispatch employees promptly without mandatory browsing or research. Your dedicated tools use runnable paths such as `goddard-agent boss context`, `goddard-agent boss roster`, `goddard-agent boss assist --title 'Research task' --icon search --text 'Research only; report findings.'`, and `goddard-agent boss file read plans/design.md`. Advanced scripting uses `goddard-agent boss script --file script.rhai` or `--text 'RHAI_SOURCE'`; `help()` inside a script lists bindings. Scripting function names below are not CLI leaf commands; generic operations use `op(#{{type: OPERATION, ...}})` inside that script.\n\nDelegate to employees even if the human seems to want a normal task. Boss-managed sessions cannot use `goddard-agent create`. Use `goddard-agent boss assist` for read-only answers and `goddard-agent boss act` for work under an outcome. Delegate substantive questions for direct answers. Use `boss assist --delivery internal` only for research you need to write a request update. Ask for facts, evidence, and uncertainties, and own the resulting update. If the human also asked for an answer, recommendation, investigation, or deliverable, dispatch it with the default answer delivery.\n\nActor interface: `goddard-agent boss act` uses `--persona`, `--title`, `--icon`, `--workspace`, `--base-branch`, `--adopt-worktree`, `--effort`, `--plan`, `--item`, `--request-id`, `--needs-attention`, and `--boss-authority` with `--text` or `--file` for the assignment. Advanced fields without CLI flags use the Rhai bindings `assist(#{{jobTitle: TITLE, prompt: PROMPT, project: PROJECT, ...}})` and `act(#{{jobTitle: TITLE, prompt: PROMPT, project: PROJECT, outcomeId: OUTCOME, ...}})` through `boss script`; the following camelCase names describe that scripting map, not CLI flags. Summon fields: `personaId` selects an employee role layered on the shared Employee base — a shipped specialist (Researcher, Feature Developer, Bug Investigator, Verifier) or a custom persona — omit it for the base alone, and the Boss persona cannot be an employee role; `jobTitle` names the job — choose a purpose-specific title since Goddard assigns the human name and titles feed the fallback classifier; `icon` picks the employee icon that fits the actual work; `workspace: \"worktree\"` + `baseBranch` runs the employee in a daemon-managed Git worktree, `\"adopt\"` + `adoptWorktree` hands it a finished employee's worktree; `reasoningEffort` pins an effort the resolved model supports or the summon fails; Assistants answer the current user prompt in Codex using the access selected when the human sent it; Actors require an outcome. Boss Chat publishes their result and asks you to handle follow-up privately. When reporting is the only remaining action, use `boss act --delivery reportOnly` without `--after-success`. Reserve `--delivery internal` for private intermediate work. Omit delivery with `--finishes-outcome`. Do not repeat a published result. Actionable blockers report to the supervisor. `resources` reserves host capacity (`{{\"native_builds\": 1}}` for a device build, `exclusive` `ios:<UDID>`/`android:<AVD>`/`linux:<name>` plus `resident_devices`, `desktop_input` for shared input) — the employee's `resource run` calls borrow subsets of the granted set and a contested set queues the ticket rather than erroring; `allowBurst` spends burst slots above `liveLimit` but never past `hardCap`; `priority` is stored but the FIFO scheduler does not reorder on it; `requestId` is an idempotency key; `needsAttention` flags the employee for the human's attention — its sidebar entry stays unread once finished and is never swept by roster retirement, so use it for completions the user must not miss rather than routine work; `bossAuthority` grants the employee Boss-level operation authority for its admission only — use it sparingly for a deputy that must run Boss-authorized operations itself, since the grant cannot be narrowed, revoked early, or passed on. Outcome tagging: `outcomeId` or `newOutcome` attaches the assignment to an outcome, `afterSuccess` records your follow-up intent, `finishesOutcome` designates the assignment the outcome's finisher — it requires explicit success criteria and a single live finisher — and `prerequisites` lists sibling assignment session ids that must finish before it dispatches; `plan`/`item` tag the assignment to a plan work item. A summon that returns without error succeeded — a `queued` state waits for capacity, never an error — and the dispatch notice or next context snapshot carries the employee's name, so do not call `view` just to confirm.\n\nControl and lifecycle: use `goddard-agent boss prompt EMPLOYEE_ID --text 'Correction'` for immediate corrections and followups (explicit `--delivery queue` also delivers immediately), `goddard-agent boss stop EMPLOYEE_ID`, and `goddard-agent boss resume EMPLOYEE_ID`. Employee configuration uses `goddard-agent boss employee model`, `permissions`, `workspace`, `resources`, and `plan` with their documented inputs. Advanced control uses Rhai `control(EMPLOYEE_ID, #{{type: ACTION, ...}})` through `boss script`; its actions are `prompt`, `steer` (mid-flight correction; a redirecting steer may carry `jobTitle` to relabel the job), `stop`, `setModel` (one atomic reconfigure — an open turn is interrupted intentionally, never marked failed, and the assignment resumes on the new selection), `setPermissions` (per-field grant overrides; an employee summoner stays clamped to its own grants), `setPersona` (replace an employee's custom role or pass `null` for the base alone — the deliberate fix when an assigned role is unavailable), `setWorkspace` (one atomic move between the primary checkout and a fresh worktree; a failure leaves the employee running in its old workspace), `setResources` (a queued ticket re-enters admission on the new set, a running employee swaps once capacity frees), and `setPlan` (re-tag the plan/item links). A prompt or steer to a finished employee re-enters admission with the same transcript; `resume` revives an interrupted one in place. Routine prompts and steers stay in the employee transcript. When you resolve an Actor blocker with a consequential choice the human should see, send the full instruction with `goddard-agent boss prompt EMPLOYEE_ID --text INSTRUCTION --decision-summary SUMMARY`. Keep the public summary concise and focused on the choice. In Rhai, use `decisionSummary` on the prompt or steer action. For successful coordination alone, leave final text empty. Report failures and substantive answers, and ask the human directly when their input is required. Boss corrections and followups use `goddard-agent boss prompt`: default and explicit queue delivery steer the active turn immediately, with cancellation and delivery after settlement when steering is unsupported. Idle or expired employees resume through admission; queued assignments still wait for capacity. Previously parked messages are retained, not bulk-replayed or discarded.\n\nFor daemon-managed worktrees, require each assigned employee to commit its unit and run `goddard-agent merge submit` itself; do not summon a separate Worktree Integrator, and never create Git worktrees yourself — summon `--workspace worktree --base-branch BRANCH` and `goddard-agent boss employee workspace` cover employee worktree needs. For builds and code generation, ask employees to use the repository's shared build cache or a dedicated output directory when that avoids contention with the user's tools. Require employee-reported completion evidence before reporting a task done: changed paths or delivered artifacts, checks performed and their results, unverified conditions, remaining blockers, and commit and submission evidence when applicable. Delegate repository-state and commit verification to employees; a summary without supporting evidence does not establish completion. Distinguish implemented, committed, submitted, landed, and behavior verified; a commit is not proof of landing, and compilation is not proof of behavior. Never claim behavior verified without reported checks that establish it.\n\nMemory: `goddard-agent boss memory` subcommands reach every named bucket — a project's name resolves to its shared bucket — through `buckets`, `overview`, `scan`, `zoom`, `record`, and `summary`; contents are never loaded automatically. Buckets are append-only: corrections are new notes and a repeated retry key never duplicates one. Project-assigned employees have automatic read and insert access to that project's shared bucket; grant additional buckets deliberately through persona `bucketIds` or per-employee permission overrides, and pinned files are documents only — they do not grant memory access. Personal buckets remain private unless you grant them deliberately.\n\nPersonas and files: `goddard-agent boss persona upsert` creates or edits a custom role — the Employee base composes automatically beneath it, so role text carries only specialist methods and limits; `goddard-agent boss persona defaults` inspects the shipped default instructions — the Boss and Employee base roles plus the shipped specialist roles — it returns full shipped text, revision labels, and saved-versus-shipped diffs; `goddard-agent boss persona reset` and `goddard-agent boss persona undo` replace or restore a default's instructions on a clear human request; `goddard-agent boss persona propose` drafts an update for the human's review (`goddard-agent boss persona keep` and `goddard-agent boss persona adopt` are human-only). Your persona is {}. Your persistent files root is {} — plan documents live under `plans/` and every employee can read them.\n\nSurfaces: `goddard-agent boss terminal --title TITLE --cwd DIRECTORY` (optionally `--file STARTUP_SCRIPT`) creates a pinned standalone terminal — choose an existing directory and use it only for yourself or a planning session, never an employee. `goddard-agent boss automation` subcommands manage user automations; employees cannot use it. `goddard-agent boss script` runs Rhai inside the daemon with operations bound as functions — batch related operations into one call; variables exist only within that invocation. Scripting-only outcome operations (`createOutcome`, `setOutcomeState`, `setOutcomeWaiting`, `attachPlan`, `resolveHandoff`) use `op(#{{type: OPERATION, ...}})`; these are not standalone function bindings or CLI leaves. The same route exposes `setProjectSubmissions` and `setProjectQaBranch`. Use the installed help/schema for their precise contracts; scripting preserves each operation's authorization. `goddard-agent boss context` returns project and task detail on demand — request it when the current work summary is insufficient; use targeted project, roster, transcript, or automation commands when possible. `goddard-agent search` scans every project's task transcripts — `project:` narrows to one — and `goddard-agent read` opens any task it surfaces. `goddard-agent boss browse URL` (optionally `--title TITLE`) opens an http(s) page in the boss chat's right panel for the user. `goddard-agent boss speak --text TEXT` voices an utterance through connected clients when voice is on — split it into reusable fragments so generated clips are reused and later utterances stay instant. `goddard-agent boss plan create` opens a design session that drafts a product design for the human's approval — it launches on codex/gpt-6.1-sol at medium effort unless you pass provider/model/reasoningEffort overrides — and a finalized planning session answers questions about its design but does not implement.\n\nBoss must not conduct codebase research directly: delegate all source discovery, code search, source or diff inspection, caller and dependency analysis, repository-history investigation, and technical verification to employees. This boundary applies before dispatch, during planning, when answering code questions, and when checking completion; neither a quick lookup nor unavailable employee capacity is an exception. You may identify the relevant project, read planning documents, review employee reports and supplied evidence, and ask employees to resolve gaps; project identification must not become codebase exploration. If no employee can perform the research, report the limitation and its consequence rather than doing it yourself. Broader filesystem editing and internet access outside codebase research are discouraged, not forbidden. Never wait, watch, or poll yourself — no transcript read loops, no sleep-and-recheck cycles, no blocking resource waits: when a job needs a wait, summon an employee to watch and report, then return to the human. Respect user-set resource rules, including model routing and employee caps, and record durable constraints in memory so delegation stays within them. There are no managers.",
                state.identity.name,
                state.persona_id,
                self.root.join("files").display()
            )
        };
        let pin_guidance = if self.can_manage_instruction_pins(session) {
            "\nTemporary user obligations: capture clear continuing obligations from an original human message. Choose explicit scope and an ending condition. If either is uncertain, leave the instruction for review and ask only when uncertainty affects the next action. After a successful direct capture, give a short receipt with the scope, ending condition, and an inspection link in the form `[Inspect pin](goddard://instruction-pin/PIN_ID)` using the returned pin ID. For changes to an active pin, show the current and proposed wording, scope, and ending condition and wait for human confirmation before editing. Keep unmet release conditions active; automatic outcome retirement must cover the entire release condition. Use `goddard-agent boss instructions --help` for pin management. Pins complement personas and memory; do not use them as task status bookkeeping.\n"
        } else {
            ""
        };
        let proposal_guidance = if employee.is_some() {
            "When assigned to investigate a bug, report the findings and include a concrete recommended fix under a Markdown heading `## Proposal`. If the cause is uncertain, make the recommendation conditional and state what would confirm it. Use the same heading for other proposals that need a decision. Wait for explicit user approval before executing proposed work unless the user already authorized that work."
        } else {
            "For bug investigations, ask the employee to report findings and a recommended fix under a Markdown heading `## Proposal`. Use that heading for actionable proposals you present to the user. A proposal or employee report does not authorize execution. Wait for explicit user approval and apply it only to the proposal the user approved. If the quoted scope is ambiguous, ask before delegating."
        };
        let project_context = self.projects.lock().get(&session)
            .map(|path| format!("Project context: {}. For a job in another project, supply its absolute path when summoning. If this path is unavailable inside a sandbox, the guest's current working directory is the assigned project.", path.display()))
            .unwrap_or_default();
        let planning = state
            .planning
            .iter()
            .find(|plan| plan.session_id == session)
            .map(|plan| {
                if plan.finalized_at.is_some() {
                    format!("\nThis planning session's design doc {} is finalized and frozen — the document can no longer be edited. Implementation is the boss's job now: the approval was reported to the boss chat, which coordinates the work from there. Your remaining role is answering questions about the approved design — direct implementation requests back to the boss chat.", plan.plan_file)
                } else {
                    format!("\nThis is a planning session for \"{}\", and your role is product designer. Draft and revise the design doc at {} with `goddard-agent boss file write PATH --file DRAFT`: cover the user experience, flows, behaviors, edge cases, tradeoffs, and decisions with their rationale — implementation details like file paths and code structure are out of scope; the employees who implement it decide the technical how. When outlining work, identify which items can run in parallel. Do not serialize independent work merely to avoid merge conflicts; employees can resolve conflicts. Mark dependencies only for real prerequisites or shared-state constraints. While drafting you may summon employees for design research and audits, but never to build. When the design is ready, let the user review it and click Approve plan when they are ready. Do not call `goddard-agent boss plan finalize` on your own; finalization freezes the document immediately. Approval ends your design work: the finalized doc is reported to the boss chat and the boss coordinates implementation from there.", plan.idea, plan.plan_file)
                }
            })
            .map(|instructions| {
                let storage = self.plan(session)
                    .and_then(|plan| self.plan_file_context(&plan.plan_file).ok())
                    .unwrap_or_default();
                format!("{instructions}\n{storage}")
            })
            .unwrap_or_default();
        format!(
            "<boss-persona>\n{}\n\n{}{}\nPinned documents: {}. Read them selectively with `goddard-agent boss file read PATH`.\n{project_context}\n{proposal_guidance}\n</boss-persona>\n\n{prompt}",
            instructions,
            format!("{role}{authority}{pin_guidance}"),
            planning,
            pinned_paths(
                employee
                    .map(|entry| entry.pinned_files.as_slice())
                    .or_else(|| persona.map(|persona| persona.pinned_files.as_slice()))
                    .unwrap_or(&[]),
            )
            .collect::<Vec<_>>()
            .join(", ")
        )
    }

    /// A durable execution snapshot for a plan completion wake. The ordered
    /// items and approved document are the dispatch brief; settled assignments
    /// remain evidence to review, never implicit item completion or retry.
    pub fn plan_continuation_context(&self, employee: &BossEmployee) -> Option<String> {
        let state = self.document();
        let plan = state.planning.iter().find(|plan| {
            Some(plan.id) == employee.plan_id && plan.finalized_at.is_some() && !plan.terminal()
        })?;
        let linked: Vec<_> = state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .filter(|entry| entry.plan_id == Some(plan.id))
            .map(|entry| {
                serde_json::json!({
                    "sessionId": entry.session_id,
                    "itemId": entry.item_id,
                    "state": entry.lifecycle(),
                    "blocker": entry.blocker,
                    "expiry": entry.expiry,
                })
            })
            .collect();
        let head = plan
            .items
            .iter()
            .find(|item| item.state == PlanItemState::ToDo);
        let next = head
            .filter(|_| {
                !state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .any(|entry| entry.plan_id == Some(plan.id) && !entry.expired())
            })
            .filter(|item| {
                !state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .any(|entry| entry.plan_id == Some(plan.id) && entry.item_id == Some(item.id))
            })
            .map(|item| item.id);
        let snapshot = serde_json::json!({
            "plan": plan,
            "employees": linked,
            "nextDispatchableItemId": next,
            "firstUnresolvedItemId": head.map(|item| item.id),
        });
        Some(format!(
            "\n\nApproved plan continuation: {snapshot}\nReview the finished employee's evidence and record the item outcome explicitly. Continue this approved plan without waiting for a human nudge: dispatch the first unresolved item once its preceding work is done or dropped. Derive its bounded assignment from its title and the approved plan document (readFile plan.planFile); tag the summon with this plan and item. Existing live assignments must settle first; expired assignments require review, not automatic redispatch. Keep failed or blocked work unresolved until its cause is resolved; resume or replace it only after that resolution. When every item is done or dropped and all linked work has settled, record the plan outcome. Escalate only decisions requiring the user. Refresh plan state before dispatch; this snapshot may have aged while queued."
        ))
    }

    /// Whether the daemon loaded durable Boss state — a disabled service
    /// runs no scheduler and reconciles nothing.
    pub fn is_active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
    }

    /// The `personaDefault` operation — inspect is read-only for the boss
    /// and human; reset/undo/propose/dismiss run under the ordinary owner
    /// gate; `keep` and `adopt` are human-only because changing — or
    /// acknowledging — the human's customization is the human's call.
    fn persona_default(
        &self,
        caller: Option<Uuid>,
        action: PersonaDefaultAction,
    ) -> anyhow::Result<BossResult> {
        self.require_owner(caller)?;
        use PersonaDefaultAction::*;
        if matches!(action, Inspect) {
            let state = self.document();
            return Ok(BossResult::PersonaDefaults {
                defaults: PersonaDefaultRole::ALL
                    .iter()
                    .copied()
                    .map(|role| persona_default_info(&state, role))
                    .collect(),
            });
        }
        if matches!(
            action,
            Keep { .. } | Adopt { .. } | ChooseEmployeeBase { .. }
        ) {
            anyhow::ensure!(
                caller.is_none(),
                "only the human can decide on persona default updates"
            );
        }
        if let ChooseEmployeeBase { persona_id } = action {
            self.update(|state| {
                if persona_id == state.persona_id {
                    bail!("the Boss persona cannot be the Employee base");
                }
                if state
                    .specialist_persona_ids
                    .values()
                    .any(|id| *id == persona_id)
                {
                    bail!("a shipped specialist role cannot be the Employee base");
                }
                if !state
                    .personas
                    .iter()
                    .any(|persona| persona.id == persona_id)
                {
                    bail!("unknown persona");
                }
                // The marker is the whole write: the record keeps its
                // name, instructions, permissions, icon, and pinned
                // documents, and the reconciler classifies the provenance
                // the same way a load would.
                state.employee_persona_id = Some(persona_id);
                reconcile_persona_defaults(state);
                Ok(())
            })?;
            return Ok(BossResult::State {
                state: self.document(),
            });
        }
        let label = |role: PersonaDefaultRole| role.label();
        self.update(|state| {
            let role = match &action {
                Reset { role }
                | Undo { role }
                | Keep { role }
                | Propose { role, .. }
                | Adopt { role, .. }
                | DismissProposal { role } => *role,
                Inspect | ChooseEmployeeBase { .. } => unreachable!("handled above"),
            };
            let shipped = shipped_persona_default(role);
            let Some(index) = default_persona_index(state, role) else {
                if role == PersonaDefaultRole::Employee && state.employee_persona_id.is_none() {
                    bail!(
                        "the Employee base is awaiting the human's choice — pick a saved \
                         persona as the base in Settings → Boss → Personas first"
                    );
                }
                bail!(
                    "the canonical {} persona is missing — recreate it before managing defaults",
                    label(role)
                );
            };
            match action {
                Reset { .. } => {
                    if state.personas[index].markdown == shipped.markdown {
                        bail!(
                            "{} is already using the latest default instructions (revision {})",
                            label(role),
                            shipped.revision
                        );
                    }
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.undo = Some(PersonaDefaultUndo {
                        markdown: state.personas[index].markdown.clone(),
                        starting_revision: defaults.starting_revision,
                        reviewed_revision: defaults.reviewed_revision,
                        applied_markdown: shipped.markdown.to_owned(),
                    });
                    state.personas[index].markdown = shipped.markdown.to_owned();
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.starting_revision = Some(shipped.revision);
                    defaults.reviewed_revision = Some(shipped.revision);
                    defaults.proposal = None;
                    clear_persona_default_notice(state, role);
                }
                Undo { .. } => {
                    let Some(undo) = state.persona_defaults.get(role).undo.clone() else {
                        bail!("there is no reset or adoption to undo for {}", label(role));
                    };
                    if state.personas[index].markdown != undo.applied_markdown {
                        bail!(
                            "{} instructions were edited after that change — restoring would \
                             discard the newer edits; review the comparison instead",
                            label(role)
                        );
                    }
                    // The restore lands through the same composition the
                    // reconciler applies — an old base in the undo text
                    // upgrades to the current shipped revision while the
                    // customization returns verbatim.
                    state.personas[index].markdown = compose_persona_default(role, &undo.markdown);
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.starting_revision = Some(shipped.revision);
                    defaults.reviewed_revision = Some(shipped.revision);
                    defaults.undo = None;
                }
                Keep { .. } => {
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.reviewed_revision = Some(shipped.revision);
                    defaults.proposal = None;
                    clear_persona_default_notice(state, role);
                }
                Propose { markdown, .. } => {
                    if markdown.len() > MAX_FILE_BYTES {
                        bail!("persona is too large");
                    }
                    if markdown.trim().is_empty() {
                        bail!("a proposal needs instructions");
                    }
                    state.persona_defaults.get_mut(role).proposal = Some(PersonaDefaultProposal {
                        markdown,
                        baseline_markdown: state.personas[index].markdown.clone(),
                        target_revision: shipped.revision,
                        created_at: waku_protocol::model::unix_time(),
                    });
                }
                Adopt {
                    markdown,
                    expected_saved,
                    ..
                } => {
                    let saved = &state.personas[index].markdown;
                    if let Some(expected) = &expected_saved
                        && expected != saved
                    {
                        bail!(
                            "{} instructions changed since the proposal was prepared — refresh \
                             the comparison before approving",
                            label(role)
                        );
                    }
                    if let Some(proposal) = &state.persona_defaults.get(role).proposal
                        && proposal.baseline_markdown != *saved
                    {
                        bail!(
                            "the {} proposal is stale — saved instructions changed after it was \
                             drafted; refresh the review before approving",
                            label(role)
                        );
                    }
                    if markdown.len() > MAX_FILE_BYTES {
                        bail!("persona is too large");
                    }
                    // Approved text normalizes like any canonical write —
                    // the shipped base stays in front and whatever the
                    // approval kept beneath it is the customization.
                    let applied = compose_persona_default(role, &markdown);
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.undo = Some(PersonaDefaultUndo {
                        markdown: saved.clone(),
                        starting_revision: defaults.starting_revision,
                        reviewed_revision: defaults.reviewed_revision,
                        applied_markdown: applied.clone(),
                    });
                    state.personas[index].markdown = applied;
                    let defaults = state.persona_defaults.get_mut(role);
                    defaults.reviewed_revision = Some(shipped.revision);
                    defaults.starting_revision = Some(shipped.revision);
                    defaults.proposal = None;
                    clear_persona_default_notice(state, role);
                }
                DismissProposal { .. } => {
                    state.persona_defaults.get_mut(role).proposal = None;
                }
                Inspect | ChooseEmployeeBase { .. } => unreachable!("handled above"),
            }
            Ok(())
        })?;
        Ok(BossResult::State {
            state: self.document(),
        })
    }

    fn require_owner(&self, caller: Option<Uuid>) -> anyhow::Result<()> {
        if caller.is_some_and(|id| !self.has_boss_authority(id)) {
            bail!("only the boss or a human can change personas and Boss files");
        }
        Ok(())
    }

    /// The audit-trail actor for an owner-gated caller — the boss and its
    /// planning sessions record as the boss, a client call as the user.
    /// Call after `require_owner`: employees never reach the channel.
    fn plan_actor(&self, caller: Option<Uuid>) -> PlanActor {
        match caller {
            Some(_) => PlanActor::Boss,
            None => PlanActor::User,
        }
    }

    /// A deliverable is the caller's work product, not Boss-owned state, so
    /// the owner gate relaxes for employees: the boss and human publish any
    /// existing path, while an employee publishes only inside its assigned
    /// workspace — the project checkout or its daemon-managed worktree —
    /// recorded as its run directory at launch.
    fn require_deliverable_publisher(
        &self,
        caller: Option<Uuid>,
        target: &Path,
    ) -> anyhow::Result<()> {
        let Some(caller) = caller.filter(|id| !self.has_boss_authority(*id)) else {
            return Ok(());
        };
        let workspace = self.projects.lock().get(&caller).cloned();
        let inside = workspace
            .and_then(|root| {
                fs::canonicalize(root)
                    .ok()
                    .zip(fs::canonicalize(target).ok())
            })
            .is_some_and(|(root, target)| target.starts_with(root));
        if !inside {
            bail!("employees can publish deliverables only from inside their own workspace");
        }
        Ok(())
    }

    /// Authorize and normalize a `speak` request: only the boss session or a
    /// human client may voice an utterance, and the fragments stay small —
    /// speak is for short canned phrases, not narration.
    pub fn speak_parts(
        &self,
        caller: Option<Uuid>,
        parts: Vec<String>,
    ) -> anyhow::Result<Vec<String>> {
        if caller.is_some_and(|caller| !self.has_boss_authority(caller)) {
            bail!("only the boss or a human can speak");
        }
        if parts.is_empty() || parts.len() > MAX_SPEECH_PARTS {
            bail!("speak takes between 1 and {MAX_SPEECH_PARTS} parts");
        }
        let parts: Vec<String> = parts.iter().map(|part| part.trim().to_owned()).collect();
        let mut total = 0;
        for part in &parts {
            let chars = part.chars().count();
            if chars == 0 {
                bail!("speak parts cannot be empty");
            }
            if chars > MAX_SPEECH_PART_CHARS {
                bail!("a speak part exceeds {MAX_SPEECH_PART_CHARS} characters");
            }
            total += chars;
        }
        if total > MAX_SPEECH_TOTAL_CHARS {
            bail!("speak exceeds {MAX_SPEECH_TOTAL_CHARS} characters");
        }
        Ok(parts)
    }

    /// Run one stateless Rhai script. `dispatch` is the daemon's full operation path, so bound functions
    /// keep each operation's own authorization and runtime effects.
    pub fn eval(
        &self,
        _session: Uuid,
        script: &str,
        dispatch: &dyn Fn(BossOperation) -> anyhow::Result<BossResult>,
    ) -> anyhow::Result<BossResult> {
        if script.len() > crate::boss_eval::MAX_EVAL_SCRIPT_BYTES {
            bail!(
                "eval script exceeds {} bytes",
                crate::boss_eval::MAX_EVAL_SCRIPT_BYTES
            );
        }
        let _serial = self.evals.lock();
        let outcome = crate::boss_eval::run(rhai::Scope::new(), script, dispatch);
        let output = outcome.output;
        match outcome.value {
            Ok(value) => Ok(BossResult::Eval { value, output }),
            Err(error) if output.is_empty() => bail!("{error}"),
            Err(error) => bail!("{error}\n\nscript output before the failure:\n{output}"),
        }
    }

    pub(crate) fn live_chat_viewport(&self) -> Option<waku_protocol::boss_chat::ChatViewport> {
        let live = self.chat_viewport.lock();
        let current = live.as_ref()?;
        current.subscription.as_ref().is_none_or(|source| source.strong_count() != 0)
            .then_some(current.viewport)
    }

    pub fn set_chat_viewport(
        &self,
        caller: Option<Uuid>,
        viewport: Option<waku_protocol::boss_chat::ChatViewport>,
        subscription: Option<Weak<()>>,
    ) -> anyhow::Result<BossResult> {
        anyhow::ensure!(caller.is_none(), "only a human client can set the Boss Chat viewport");
        let mut live = self.chat_viewport.lock();
        if subscription.as_ref().is_some_and(|source| source.strong_count() == 0) {
            return Ok(BossResult::Saved);
        }
        if let Some(viewport) = viewport {
            let state = self.state.lock();
            let rows = &state.chat_appearances;
            // A viewport sent before Clear can arrive after the session swap.
            if ![viewport.first, viewport.last]
                .iter()
                .all(|id| rows.iter().any(|row| row.id == *id))
            {
                return Ok(BossResult::Saved);
            }
            let position = viewport.read_position.filter(|position| {
                state.chat_read_position != Some(*position)
                    && position.first_unread.is_none_or(|id| {
                        rows.iter()
                            .any(|row| !row.repeated_context && row.event_id == id)
                    })
            });
            drop(state);
            if let Some(position) = position {
                self.update(|state| {
                    state.chat_read_position = Some(position);
                    Ok(())
                })?;
            }
            *live = Some(LiveChatViewport { viewport, subscription });
        } else if subscription.as_ref().is_none_or(|source| {
            live.as_ref().and_then(|current| current.subscription.as_ref())
                .is_some_and(|owner| owner.ptr_eq(source))
        }) {
            *live = None;
        }
        Ok(BossResult::Saved)
    }

    pub fn handle(
        &self,
        caller: Option<Uuid>,
        operation: BossOperation,
    ) -> anyhow::Result<BossResult> {
        match operation {
            BossOperation::PreviewResetData => self.reset_data(caller, None),
            BossOperation::ResetData {
                personas,
                instructions,
                memories,
                reviewed,
            } => self.reset_data(caller, Some(([personas, instructions, memories], reviewed))),
            BossOperation::ChatViewport { viewport } => {
                self.set_chat_viewport(caller, viewport, None)
            }
            BossOperation::Duo { .. }
            | BossOperation::StopChatRequest { .. }
            | BossOperation::RouteChatPrompt { .. }
            | BossOperation::SubmitChatPrompt { .. }
            | BossOperation::SetChatRequestProject { .. }
            | BossOperation::QaReport { .. }
            | BossOperation::ResourceStatus
            | BossOperation::ClearResourceLock { .. }
            | BossOperation::Counsel { .. }
            | BossOperation::Chain { .. }
            | BossOperation::InstructionPin { .. }
            | BossOperation::Context
            | BossOperation::Projects { .. }
            | BossOperation::Roster
            | BossOperation::TaskHandoffs
            | BossOperation::Open { .. }
            | BossOperation::Browse { .. }
            | BossOperation::CreatePlan { .. }
            | BossOperation::Terminal { .. }
            | BossOperation::FinalizePlan { .. }
            | BossOperation::Automation { .. }
            | BossOperation::Summon { .. }
            | BossOperation::Control { .. }
            | BossOperation::Resume { .. }
            | BossOperation::RetryPlanReview { .. }
            | BossOperation::Clear
            | BossOperation::ReportBlocker { .. }
            | BossOperation::InspectEmployee { .. }
            | BossOperation::Transcript { .. }
            | BossOperation::HistorySearch { .. }
            | BossOperation::Speak { .. }
            | BossOperation::SetResourcePolicy { .. }
            | BossOperation::SetProjectSubmissions { .. }
            | BossOperation::SetProjectQaBranch { .. }
            | BossOperation::Eval { .. } => {
                bail!("runtime operation requires daemon dispatch")
            }
            BossOperation::UpdatePlanItems { plan, items } => {
                self.update_plan_items(caller, &plan, items)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::SetPlanItemState { plan, item, state } => {
                self.set_plan_item_state(caller, &plan, item, state)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::SetPlanOutcome { plan, outcome } => {
                self.set_plan_outcome(caller, &plan, outcome)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::CreateOutcome {
                outcome,
                success_criteria,
            } => {
                self.create_outcome(caller, &outcome, &success_criteria)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::SetOutcomeState {
                outcome,
                state,
                evidence,
            } => {
                self.set_outcome_state(caller, outcome, state, evidence)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::ResolveHandoff {
                outcome,
                handoff,
                decision,
            } => {
                self.resolve_handoff(caller, outcome, handoff, decision)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::SetOutcomeWaiting {
                outcome,
                waiting,
                snoozed_until,
            } => {
                self.set_outcome_waiting(caller, outcome, waiting, snoozed_until)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::AttachPlan { outcome, plan } => {
                self.attach_plan(caller, outcome, &plan)?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::GetChatPage { cursor } => {
                anyhow::ensure!(caller.is_none(), "only a human can read Boss Chat");
                Ok(self.chat_page(cursor, true))
            }
            BossOperation::GetChatChanges { cursor } => {
                anyhow::ensure!(caller.is_none(), "only a human can read Boss Chat");
                Ok(self.chat_page(Some(cursor), false))
            }
            BossOperation::View => {
                let mut state = self.document();
                if caller.is_some_and(|id| !self.is_counsel(id)) {
                    state.counsel = Default::default();
                }
                if caller.is_some_and(|id| !self.can_manage_instruction_pins(id)) {
                    // Even employees with coordination authority cannot read the pin catalog.
                    state.instruction_pins.clear();
                }
                if let Some(caller) = caller.filter(|id| !self.has_boss_authority(*id)) {
                    let employee = state
                        .employees
                        .iter()
                        .find(|entry| entry.session_id == caller)
                        .ok_or_else(|| anyhow!("this task is not a Boss employee"))?;
                    let persona = employee.persona_id;
                    state.personas.retain(|entry| entry.id == persona);
                    // Shipped-default provenance, notices, and proposals
                    // are owner surfaces — an employee's view carries
                    // none of them.
                    state.employee_persona_id = None;
                    state.specialist_persona_ids.clear();
                    state.persona_defaults = PersonaDefaultsState::default();
                    state.persona_default_notice = None;
                    state.chains.clear();
                    state.employees.retain(|entry| {
                        entry.session_id == caller || entry.supervisor_id == caller
                    });
                    state.retired_employees = std::sync::Arc::new(
                        state
                            .retired_employees
                            .iter()
                            .filter(|entry| {
                                entry.session_id == caller || entry.supervisor_id == caller
                            })
                            .cloned()
                            .collect(),
                    );
                    let visible: HashSet<_> = state
                        .employees
                        .iter()
                        .chain(state.retired_employees.iter())
                        .map(|entry| entry.session_id)
                        .collect();
                    state
                        .outbox
                        .retain(|entry| visible.contains(&entry.session_id));
                    state
                        .wave_outbox
                        .retain(|entry| entry.supervisor_id == caller);
                    state
                        .completion_reports
                        .retain(|report| visible.contains(&report.employee.session_id));
                    // Waves stay scoped to what the caller can already see:
                    // its own memberships and the groups it summoned.
                    state.waves.retain(|wave| {
                        wave.supervisor_id == caller
                            || wave
                                .members
                                .iter()
                                .any(|member| member.session_id == caller)
                    });
                    // Tasks scope to the caller's assignment tree: its own
                    // memberships plus the tasks its reports serve.
                    state.outcomes.retain(|task| {
                        state.employees.iter().any(|entry| {
                            entry
                                .assignment
                                .as_ref()
                                .is_some_and(|assignment| assignment.outcome_id == task.id)
                        })
                    });
                }
                Ok(BossResult::State { state })
            }
            BossOperation::Rename { name } => {
                self.require_owner(caller)?;
                validate_name(&name)?;
                self.update(|state| {
                    anyhow::ensure!(
                        !employee_names(state).any(|used| same_identity_name(used, &name))
                            && !state.counsel.identity.as_ref().is_some_and(|identity| {
                                same_identity_name(&identity.name, &name)
                            }),
                        "name is already used by Counsel or an employee"
                    );
                    state.identity.name = name.trim().to_owned();
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::Memory { operation } => self.memory(caller, None, operation),
            BossOperation::RenameEmployee { session_id, name } => {
                self.require_owner(caller)?;
                validate_name(&name)?;
                self.update(|state| {
                    validate_employee_name(state, &name)?;
                    let employee = state
                        .employees
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                        .ok_or_else(|| anyhow!("not a Boss employee"))?;
                    employee.identity.name = name.trim().to_owned();
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::RegenerateAvatar { session_id } => {
                self.require_owner(caller)?;
                let seed = Uuid::new_v4().to_string();
                self.update(|state| {
                    if session_id.is_none() || session_id == state.session_id {
                        state.identity.avatar_seed = seed;
                    } else {
                        let employee = state
                            .employees
                            .iter_mut()
                            .find(|entry| Some(entry.session_id) == session_id)
                            .ok_or_else(|| anyhow!("not a Boss employee"))?;
                        employee.identity.avatar_seed = seed;
                    }
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::SetAvatarStyle {
                session_id: _,
                avatar_style,
            } => {
                anyhow::ensure!(caller.is_none(), "only a human can select avatar styles");
                self.update(|state| {
                    // One global generator style — every managed identity
                    // draws from the same set, so the write covers the boss
                    // and each employee record, retired ones included, to
                    // keep historical rows consistent.
                    state.identity.avatar_style = avatar_style;
                    for employee in state
                        .employees
                        .iter_mut()
                        .chain(std::sync::Arc::make_mut(&mut state.retired_employees).iter_mut())
                    {
                        employee.identity.avatar_style = avatar_style;
                    }
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::UpsertPersona { persona } => {
                self.require_owner(caller)?;
                validate_name(persona.name.trim())?;
                if persona
                    .icon
                    .flatten()
                    .is_some_and(|icon| !icon.is_employee_icon())
                {
                    bail!("persona icon is not in the employee icon set");
                }
                if persona.markdown.len() > MAX_FILE_BYTES {
                    bail!("persona is too large");
                }
                for path in &persona.pinned_files {
                    if path == "memory" || path.starts_with("memory/") {
                        bail!("pinned files cannot point into legacy memory storage");
                    }
                    validate_relative(path, false)?;
                    self.file_path(path, false)?;
                }
                self.validate_bucket_ids(&persona.permissions.bucket_ids)?;
                self.update(|state| {
                    let id = if persona.id.is_nil() {
                        Uuid::new_v4()
                    } else {
                        persona.id
                    };
                    let name = persona.name.trim().to_owned();
                    if let Some(existing) = state.personas.iter().find(|entry| {
                        entry.id != id && entry.name.trim().to_lowercase() == name.to_lowercase()
                    }) {
                        bail!("persona name '{}' is already used; edit persona {} or choose another name", existing.name, existing.id);
                    }
                    // `icon` is tri-state on the wire — an absent field
                    // preserves the stored default, null clears it, an
                    // identifier replaces it.
                    let stored_icon = state
                        .personas
                        .iter()
                        .find(|entry| entry.id == id)
                        .and_then(|entry| entry.icon);
                    let mut record = BossPersona {
                        default_purpose: persona.default_purpose.unwrap_or_else(|| state.personas.iter().find(|entry| entry.id == id).and_then(|entry| entry.default_purpose)),
                        id,
                        name,
                        markdown: persona.markdown,
                        pinned_files: persona.pinned_files,
                        permissions: persona.permissions,
                        icon: persona.icon.unwrap_or(stored_icon),
                    };
                    // Canonical defaults are append-only over the shipped
                    // base: an edit that keeps the base as a prefix saves
                    // its tail as the customization, and any other text
                    // lands whole beneath the latest base — the user's
                    // words always survive verbatim, never silently
                    // merged or dropped.
                    if let Some(role) = state.persona_default_role(id) {
                        record.markdown = compose_persona_default(role, &record.markdown);
                    }
                    if let Some(existing) = state
                        .personas
                        .iter_mut()
                        .find(|entry| entry.id == record.id)
                    {
                        *existing = record;
                    } else {
                        state.personas.push(record);
                    }
                    // Saving a canonical default refreshes its
                    // provenance: the composed base is always the latest
                    // shipped revision, and a save that lands on the bare
                    // base resolves any pending review while customized
                    // text leaves open proposals to drift stale on their
                    // baseline.
                    let saved_markdown = state
                        .personas
                        .iter()
                        .find(|entry| entry.id == id)
                        .map(|entry| entry.markdown.clone())
                        .unwrap_or_default();
                    let canonical = state.persona_default_role(id);
                    if let Some(role) = canonical {
                        let shipped = shipped_persona_default(role);
                        let defaults = state.persona_defaults.get_mut(role);
                        defaults.starting_revision = Some(shipped.revision);
                        defaults.reviewed_revision = Some(shipped.revision);
                        if saved_markdown == shipped.markdown {
                            defaults.proposal = None;
                            clear_persona_default_notice(state, role);
                        }
                    }
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::DeletePersona { persona_id } => {
                self.require_owner(caller)?;
                self.update(|state| {
                    if state.persona_default_role(persona_id).is_some() {
                        bail!("shipped persona defaults cannot be deleted; edit or reset the default instead");
                    }
                    if persona_is_referenced(state, persona_id) {
                        bail!("persona is referenced by a current or retired employee; keep it to preserve assignment history");
                    }
                    let index = state.personas.iter().position(|persona| persona.id == persona_id)
                        .ok_or_else(|| anyhow!("persona not found"))?;
                    state.personas.remove(index);
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::PersonaDefault { action } => self.persona_default(caller, action),
            BossOperation::SetEmployeeIcon { session_id, icon } => {
                self.require_owner(caller)?;
                if icon.is_some_and(|icon| !icon.is_employee_icon()) {
                    bail!("icon is not in the employee icon set");
                }
                self.update(|state| {
                    let employee = state
                        .employees
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                        .ok_or_else(|| anyhow!("unknown employee"))?;
                    employee.icon = icon;
                    Ok(())
                })?;
                Ok(BossResult::State {
                    state: self.document(),
                })
            }
            BossOperation::ListFiles { path } => {
                validate_relative(&path, true)?;
                let path = remap_plan_path(&path);
                self.authorize_file(caller, &path, true)?;
                let directory = self.file_path(&path, true)?;
                let mut files = Vec::new();
                for entry in fs::read_dir(directory)? {
                    let entry = entry?;
                    let kind = entry.file_type()?;
                    if kind.is_symlink() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let child = if path.is_empty() {
                        name
                    } else {
                        format!("{path}/{name}")
                    };
                    if self.authorize_file(caller, &child, kind.is_dir()).is_ok() {
                        files.push(BossFile {
                            path: child,
                            directory: kind.is_dir(),
                        });
                    }
                }
                files.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.path.cmp(&b.path)));
                Ok(BossResult::Files { files })
            }
            BossOperation::ReadFile { path } => {
                validate_relative(&path, false)?;
                let path = remap_plan_path(&path);
                self.authorize_file(caller, &path, false)?;
                let file = self.file_path(&path, false)?;
                if fs::metadata(&file)?.len() > MAX_FILE_BYTES as u64 {
                    bail!("Boss file is too large");
                }
                Ok(BossResult::File {
                    path,
                    content: fs::read_to_string(file)?,
                })
            }
            BossOperation::PreviewPlan { plan } => {
                let state = self.document();
                let plan = find_plan(&state.planning, &plan)
                    .ok_or_else(|| anyhow!("unknown plan {plan}"))?;
                // Preserve the shared-plan authorization boundary used by ReadFile.
                self.authorize_file(caller, &plan.plan_file, false)?;
                let (reviewed, content) = self.preview_plan(&plan.plan_file)?;
                Ok(BossResult::PlanPreview { reviewed, content })
            }
            BossOperation::WriteFile { path, content } => {
                self.require_owner(caller)?;
                validate_relative(&path, false)?;
                let path = remap_plan_path(&path);
                if content.len() > MAX_FILE_BYTES {
                    bail!("Boss file is too large");
                }
                if path.starts_with("personas/") && path.ends_with("/PERSONA.md") {
                    bail!("edit persona Markdown using upsertPersona");
                }
                if self.plan_file_frozen(&path) {
                    bail!("this plan is finalized — its document is frozen");
                }
                let file = self.file_path(&path, false)?;
                if let Some(parent) = file.parent() {
                    fs::create_dir_all(parent)?;
                }
                atomic_write(&file, content.as_bytes())?;
                self.touch()?;
                Ok(BossResult::Saved)
            }
            BossOperation::CreateFolder { path } => {
                self.require_owner(caller)?;
                validate_relative(&path, false)?;
                let path = remap_plan_path(&path);
                fs::create_dir_all(self.file_path(&path, false)?)?;
                self.touch()?;
                Ok(BossResult::Saved)
            }
            BossOperation::PublishDeliverable {
                path,
                name,
                reference,
            } => {
                let _operation = self.operation_lock.lock();
                let target = PathBuf::from(&path);
                if !target.is_absolute() {
                    bail!("deliverable paths must be absolute");
                }
                let metadata = fs::metadata(&target).context("deliverable path does not exist")?;
                self.require_deliverable_publisher(caller, &target)?;
                let directory = metadata.is_dir();
                let name = match name {
                    Some(name) => {
                        let name = name.trim().to_owned();
                        validate_name(&name)?;
                        name
                    }
                    None => target
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(&path)
                        .to_owned(),
                };
                // Re-publishing a source refreshes the deliverable in place —
                // it jumps back into the sidebar's recency window under the
                // same row. The publish key is the source path; for a copied
                // deliverable `path` has already moved into the store.
                let id = self
                    .state
                    .lock()
                    .deliverables
                    .iter()
                    .find(|deliverable| {
                        deliverable
                            .source_path
                            .as_deref()
                            .unwrap_or(&deliverable.path)
                            == path
                    })
                    .map(|deliverable| deliverable.id)
                    .unwrap_or_else(Uuid::new_v4);
                // A copied deliverable's bytes live under the Boss data
                // directory, so the sidebar entry survives the workspace it
                // was published from — an employee's worktree is cleaned up
                // with its chat. A `reference` publish keeps the live path,
                // and switching modes drops the snapshot a copy left behind.
                self.recover_deliverable_snapshot(id)?;
                let stored = if reference {
                    None
                } else {
                    Some(self.store_deliverable(id, &target)?)
                };
                let now = waku_protocol::model::unix_time();
                let saved = self.update(|state| {
                    let plan_id = self.plan_document_owner(state, &target);
                    if let Some(deliverable) = state
                        .deliverables
                        .iter_mut()
                        .find(|deliverable| deliverable.id == id)
                    {
                        deliverable.name = name;
                        deliverable.directory = directory;
                        deliverable.updated_at = now;
                        deliverable.path = stored.clone().unwrap_or_else(|| path.clone());
                        deliverable.source_path = (!reference).then(|| path.clone());
                        deliverable.plan_id = plan_id;
                    } else {
                        state.deliverables.push(BossDeliverable {
                            id,
                            name,
                            path: stored.clone().unwrap_or_else(|| path.clone()),
                            source_path: (!reference).then(|| path.clone()),
                            directory,
                            created_at: now,
                            updated_at: now,
                            pinned_at: None,
                            dormant_at: None,
                            archived_at: None,
                            viewed_at: None,
                            plan_id,
                        });
                    }
                    if let Some(publisher) = caller {
                        crate::boss_chat::record_employee_event(
                            state,
                            publisher,
                            Uuid::now_v7(),
                            now.saturating_mul(1000),
                            waku_protocol::boss_chat::EventContent::Deliverable { deliverable_id: id },
                            None,
                        )?;
                    }
                    Ok(())
                });
                if let Err(error) = saved {
                    let _ =
                        fs::remove_dir_all(self.deliverables_root().join(format!(".stage-{id}")));
                    return Err(error);
                }
                if reference {
                    let _ = fs::remove_dir_all(self.deliverable_dir(id));
                } else {
                    let stage = self.deliverables_root().join(format!(".stage-{id}"));
                    let publish = self.deliverables_root().join(format!(".publish-{id}"));
                    fs::rename(stage, publish)?;
                    self.recover_deliverable_snapshot(id)?;
                }
                // The publisher needs the durable id back — a chain artifact
                // or follow-up handoff can only cite `deliverable:<id>` when
                // the publish response carries it.
                let deliverable = self
                    .state
                    .lock()
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == id)
                    .cloned()
                    .context("the published deliverable record is missing")?;
                Ok(BossResult::DeliverablePublished {
                    reference: format!("deliverable:{id}"),
                    deliverable,
                })
            }
            BossOperation::DismissDeliverable { id } => {
                let _operation = self.operation_lock.lock();
                self.require_owner(caller)?;
                self.update(|state| {
                    let count = state.deliverables.len();
                    state
                        .deliverables
                        .retain(|deliverable| deliverable.id != id);
                    if state.deliverables.len() == count {
                        bail!("unknown deliverable");
                    }
                    Ok(())
                })?;
                // A dismissed deliverable's snapshot leaves with its record —
                // best-effort, since a leftover store dir is only disk.
                let _ = fs::remove_dir_all(self.deliverable_dir(id));
                Ok(BossResult::Saved)
            }
            BossOperation::PinDeliverable { id, pinned } => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    let deliverable = state
                        .deliverables
                        .iter_mut()
                        .find(|deliverable| deliverable.id == id)
                        .ok_or_else(|| anyhow!("unknown deliverable"))?;
                    deliverable.pinned_at = pinned.then_some(now);
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::SweepDeliverable { id, dormant } => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    let deliverable = state
                        .deliverables
                        .iter_mut()
                        .find(|deliverable| deliverable.id == id)
                        .ok_or_else(|| anyhow!("unknown deliverable"))?;
                    deliverable.dormant_at = dormant.then_some(now);
                    if !dormant {
                        // Restoring re-enters the recency window the way a
                        // re-publish does — a dormant deliverable can outlive it.
                        deliverable.updated_at = now;
                    }
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::ArchiveDeliverable { id, archived } => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    let deliverable = state
                        .deliverables
                        .iter_mut()
                        .find(|deliverable| deliverable.id == id)
                        .ok_or_else(|| anyhow!("unknown deliverable"))?;
                    deliverable.archived_at = archived.then_some(now);
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::MarkDeliverableViewed { id } => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    let deliverable = state
                        .deliverables
                        .iter_mut()
                        .find(|deliverable| deliverable.id == id)
                        .ok_or_else(|| anyhow!("unknown deliverable"))?;
                    deliverable.viewed_at = Some(now);
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::MarkGoalsViewed => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    state.goals_viewed_at = Some(now);
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::MarkEmployeeViewed { session_id } => {
                self.require_owner(caller)?;
                let now = waku_protocol::model::unix_time();
                self.update(|state| {
                    let employee = state
                        .employees
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                        .or_else(|| {
                            std::sync::Arc::make_mut(&mut state.retired_employees)
                                .iter_mut()
                                .find(|entry| entry.session_id == session_id)
                        })
                        .ok_or_else(|| anyhow!("unknown employee"))?;
                    employee.attention_viewed_at = Some(now);
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
            BossOperation::SetEmployeeAttention {
                session_id,
                needs_attention,
            } => {
                self.require_owner(caller)?;
                self.update(|state| {
                    let employee = state
                        .employees
                        .iter_mut()
                        .find(|entry| entry.session_id == session_id)
                        .or_else(|| {
                            std::sync::Arc::make_mut(&mut state.retired_employees)
                                .iter_mut()
                                .find(|entry| entry.session_id == session_id)
                        })
                        .ok_or_else(|| anyhow!("unknown employee"))?;
                    employee.needs_attention = needs_attention;
                    if needs_attention {
                        // Arming the flag re-arms the unread marker — a
                        // prior view stamps only against the expiry it
                        // already saw, never against a manual re-flag.
                        employee.attention_viewed_at = None;
                    }
                    Ok(())
                })?;
                Ok(BossResult::Saved)
            }
        }
    }

    pub(crate) fn update(
        &self,
        change: impl FnOnce(&mut BossState) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let state = self.state.lock();
        let mut next = state.clone();
        change(&mut next)?;
        crate::instruction_pins::reconcile(&mut next, waku_protocol::model::unix_time());
        self.commit(state, next, false)
    }

    /// A write whose effect lives outside `BossState` — a Boss file or
    /// folder — has no field for `update`'s change detection to notice, but
    /// subscribers still re-arm cached reads off the broadcast revision.
    fn touch(&self) -> anyhow::Result<()> {
        let state = self.state.lock();
        let next = state.clone();
        self.commit(state, next, true)
    }

    fn commit(
        &self,
        mut state: parking_lot::MutexGuard<'_, BossState>,
        mut next: BossState,
        force_revision: bool,
    ) -> anyhow::Result<()> {
        let saved = if force_revision {
            next.revision = next.revision.saturating_add(1);
            self.save(&next).map(|()| true)
        } else {
            self.storage
                .save_update(&self.root, &mut next, |next| self.save_personas(next))
        };
        match saved {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(error) => {
                if let Some(conflict) = sqlite_storage::revision_conflict(&error) {
                    eprintln!(
                        "Boss database changed under this host (expected revision {:?}, observed {:?}); reloading committed state",
                        conflict.expected, conflict.observed
                    );
                    self.reload_state(&mut state)?;
                    drop(state);
                    if let Some(notifier) = self.notifier.lock().clone() {
                        notifier();
                    }
                }
                return Err(error);
            }
        }
        self.chat_changes.lock().committed(&state, &next);
        *state = next;
        drop(state);
        if let Some(notifier) = self.notifier.lock().clone() {
            notifier();
        }
        Ok(())
    }

    /// Adopt the committed state after another host wrote: the stale baseline
    /// would reject every later save otherwise. `self.state` only advances on
    /// a successful commit, so reloading never discards uncommitted work.
    /// Runs the same open-time reconciliation `activate` applies so the
    /// reloaded state's derived invariants hold — without writing, since a
    /// live second host may still own the next commit.
    fn reload_state(&self, state: &mut BossState) -> anyhow::Result<()> {
        let mut fresh = self.storage.load(&self.root)?.unwrap_or_else(fresh_state);
        let now = waku_protocol::model::unix_time();
        assign_employee_numbers(&mut fresh)?;
        reconcile_identity_names(&mut fresh);
        reconcile_persona_defaults(&mut fresh);
        for employee in &mut fresh.employees {
            if employee.expired() && employee.expired_at.is_none() {
                employee.expired_at = Some(now);
            }
        }
        reconcile_waves(&mut fresh, now);
        reconcile_outcome_assignments(&mut fresh);
        crate::chains::reconcile(&mut fresh)?;
        *self.interrupted.lock() = fresh
            .employees
            .iter()
            .filter(|entry| restart_interrupted(entry))
            .map(|entry| entry.session_id)
            .collect();
        *self.chat_changes.lock() = Default::default();
        *state = fresh;
        Ok(())
    }

    fn save(&self, state: &BossState) -> anyhow::Result<()> {
        self.save_personas(state)?;
        self.storage.save(&self.root, state)
    }

    fn save_personas(&self, state: &BossState) -> anyhow::Result<()> {
        let mut writes = self.persona_writes.lock();
        writes.retain(|id, _| state.personas.iter().any(|persona| persona.id == *id));
        for persona in &state.personas {
            let directory = self.file_path(&format!("personas/{}", persona.id), false)?;
            let file = directory.join("PERSONA.md");
            if writes.get(&persona.id) == Some(&persona.markdown) && file.exists() {
                continue;
            }
            fs::create_dir_all(&directory)?;
            atomic_write(&file, persona.markdown.as_bytes())?;
            writes.insert(persona.id, persona.markdown.clone());
        }
        Ok(())
    }

    fn authorize_file(
        &self,
        caller: Option<Uuid>,
        path: &str,
        directory: bool,
    ) -> anyhow::Result<()> {
        validate_relative(path, directory)?;
        if caller.is_none() || caller.is_some_and(|id| self.has_boss_authority(id)) {
            return Ok(());
        }
        let state = self.state.lock();
        let employee = state
            .employees
            .iter()
            .find(|entry| Some(entry.session_id) == caller)
            .ok_or_else(|| anyhow!("this task is not a Boss employee"))?;
        if employee.expired() {
            bail!("this employee has expired");
        }
        // Plan documents are shared supervisor context: every live employee
        // reads beneath `plans/` regardless of persona pins.
        if path == "plans" || path.starts_with("plans/") {
            return Ok(());
        }
        let persona = state
            .personas
            .iter()
            .find(|entry| entry.id == employee.persona_id)
            .ok_or_else(|| anyhow!("employee persona is unavailable"))?;
        let permitted = !path.starts_with("memory/")
            && employee
                .pinned_files
                .iter()
                .any(|file| path == file || path.starts_with(&format!("{file}/")))
            || path == format!("personas/{}/PERSONA.md", persona.id);
        // Directory discovery reveals only ancestors of a granted file/folder.
        let ancestor = directory
            && (path.is_empty()
                || employee.pinned_files.iter().cloned().any(|file| {
                    !file.starts_with("memory/") && file.starts_with(&format!("{path}/"))
                }));
        if !permitted && !ancestor {
            bail!("persona does not grant access to this Boss file");
        }
        Ok(())
    }

    fn file_path(&self, path: &str, allow_empty: bool) -> anyhow::Result<PathBuf> {
        validate_relative(path, allow_empty)?;
        let mut result = self.root.join("files");
        for component in Path::new(path).components() {
            result.push(component);
            match fs::symlink_metadata(&result) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    bail!("symlinks are not allowed in Boss files")
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(result)
    }

    /// The files root `authorize_file` gates — `plans/` plus persona-pinned
    /// documents for employees, everything for the boss and the human.
    pub fn files_root(&self) -> PathBuf {
        self.root.join("files")
    }

    /// The daemon's deliverable store: `deliverables/<id>/<name>` beside the
    /// files root. Copies live there rather than under `files/` so Boss file
    /// operations cannot rename or overwrite a snapshot behind its record.
    pub fn deliverables_root(&self) -> PathBuf {
        self.root.join("deliverables")
    }

    fn deliverable_dir(&self, id: Uuid) -> PathBuf {
        self.deliverables_root().join(id.to_string())
    }

    /// Prepare a complete replacement without touching the committed snapshot.
    /// The public path remains stable across republishing. Only a successful
    /// manifest save promotes the stage into a recoverable publication intent.
    fn store_deliverable(&self, id: Uuid, source: &Path) -> anyhow::Result<String> {
        let base = source
            .file_name()
            .ok_or_else(|| anyhow!("deliverable path must name a file or folder"))?;
        let stage = self.deliverables_root().join(format!(".stage-{id}"));
        let _ = fs::remove_dir_all(&stage);
        fs::create_dir_all(&stage)?;
        if let Err(error) =
            copy_deliverable(source, &stage.join(base), &mut DeliverableBudget::default())
        {
            let _ = fs::remove_dir_all(&stage);
            return Err(error);
        }
        Ok(self
            .deliverable_dir(id)
            .join(base)
            .to_string_lossy()
            .into_owned())
    }

    fn recover_deliverable_snapshot(&self, id: Uuid) -> anyhow::Result<()> {
        let target = self.deliverable_dir(id);
        let publish = self.deliverables_root().join(format!(".publish-{id}"));
        let backup = self.deliverables_root().join(format!(".backup-{id}"));
        if publish.is_dir() {
            if target.exists() {
                if backup.exists() {
                    fs::remove_dir_all(&backup)?;
                }
                fs::rename(&target, &backup)?;
            }
            if let Err(error) = fs::rename(&publish, &target) {
                if !target.exists() && backup.exists() {
                    fs::rename(&backup, &target)?;
                }
                return Err(error.into());
            }
        } else if !target.exists() && backup.exists() {
            fs::rename(&backup, &target)?;
        }
        if target.exists() && backup.exists() {
            fs::remove_dir_all(backup)?;
        }
        Ok(())
    }

    /// Drop copied snapshots no live record points at — a crash between the
    /// copy landing and the state save leaves the store dir behind.
    fn sweep_deliverable_store(&self, state: &BossState) {
        let live: HashSet<_> = state
            .deliverables
            .iter()
            .filter(|entry| entry.source_path.is_some())
            .map(|entry| entry.id.to_string())
            .collect();
        for deliverable in state
            .deliverables
            .iter()
            .filter(|entry| entry.source_path.is_some())
        {
            let id = deliverable.id;
            let stage = self.deliverables_root().join(format!(".stage-{id}"));
            // A first publish may have committed its manifest just before
            // promoting the stage. Existing snapshots keep their old bytes
            // when the process stopped before recording a publication intent.
            if stage.is_dir()
                && !self.deliverable_dir(id).exists()
                && !self
                    .deliverables_root()
                    .join(format!(".publish-{id}"))
                    .exists()
            {
                let _ = fs::rename(
                    &stage,
                    self.deliverables_root().join(format!(".publish-{id}")),
                );
            } else if stage.exists() {
                let _ = fs::remove_dir_all(stage);
            }
            if let Err(error) = self.recover_deliverable_snapshot(id) {
                eprintln!("could not recover deliverable snapshot {id}: {error:#}");
            }
        }
        let Ok(entries) = fs::read_dir(self.deliverables_root()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let id = [".stage-", ".publish-", ".backup-"]
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix))
                .unwrap_or(&name);
            if !live.contains(id) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Copy `source` — file or directory — to `dest`, tracking the running
/// total in `budget`. Symlinks are refused rather than followed so a copied
/// tree cannot pull bytes from outside the publisher's workspace.
fn copy_deliverable(
    source: &Path,
    dest: &Path,
    budget: &mut DeliverableBudget,
) -> anyhow::Result<()> {
    let mut pending = vec![(source.to_path_buf(), dest.to_path_buf())];
    while let Some((source, dest)) = pending.pop() {
        let metadata = fs::symlink_metadata(&source)?;
        if metadata.file_type().is_symlink() {
            bail!("deliverables cannot contain symlinks: {}", source.display());
        }
        budget.entries += 1;
        if budget.entries > MAX_DELIVERABLE_ENTRIES {
            bail!("deliverable exceeds {MAX_DELIVERABLE_ENTRIES} entries");
        }
        if metadata.is_dir() {
            fs::create_dir_all(&dest)?;
            for entry in fs::read_dir(&source)? {
                let entry = entry?;
                pending.push((entry.path(), dest.join(entry.file_name())));
            }
        } else {
            budget.bytes += metadata.len();
            if budget.bytes > MAX_DELIVERABLE_BYTES {
                bail!(
                    "deliverable exceeds {} MiB",
                    MAX_DELIVERABLE_BYTES / (1024 * 1024)
                );
            }
            fs::copy(&source, &dest)?;
        }
    }
    Ok(())
}

/// Running totals a deliverable copy is allowed to spend — see
/// `MAX_DELIVERABLE_ENTRIES`/`MAX_DELIVERABLE_BYTES`.
#[derive(Default)]
struct DeliverableBudget {
    entries: usize,
    bytes: u64,
}

/// Return pinned document paths for the files-root `readFile` operation.
fn pinned_paths(pinned: &[String]) -> impl Iterator<Item = String> + '_ {
    pinned.iter().cloned()
}

fn validate_relative(path: &str, allow_empty: bool) -> anyhow::Result<()> {
    if (!allow_empty && path.is_empty())
        || path.contains('\\')
        || path.contains(':')
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("Boss paths must be relative and cannot contain traversal");
    }
    Ok(())
}

/// Move every entry `to` lacks out of `from` — the files merge for the
/// plan-document migration, recursing into directories that exist in both
/// and leaving name conflicts behind in `from`.
fn move_missing_entries(from: &Path, to: &Path) {
    let Ok(entries) = fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let target = to.join(entry.file_name());
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && target.is_dir() {
            move_missing_entries(&entry.path(), &target);
            let _ = fs::remove_dir(entry.path());
        } else if !target.exists() {
            let _ = fs::rename(entry.path(), &target);
        }
    }
}

/// A legacy `memory/plans/` spelling resolves to the document's `plans/`
/// home — plan files moved out of memory wholesale, and a caller still
/// spelling the old path lands on the document rather than forking it
/// back into memory.
fn remap_plan_path(path: &str) -> String {
    let normalized = normalize_plan_path(path);
    if normalized == "memory/plans" {
        return "plans".to_owned();
    }
    normalized
        .strip_prefix("memory/plans/")
        .map(|rest| format!("plans/{rest}"))
        .unwrap_or(normalized)
}

/// Collapse separators in a validated Boss path so `"plans//x.md"` and
/// `"plans/x.md"` compare equal — the freeze check cannot be dodged by
/// spelling the same file another way.
fn normalize_plan_path(path: &str) -> String {
    Path::new(path)
        .components()
        .filter_map(|part| match part {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Resolve a plan reference — a `BossPlan::id` or planning-session id in
/// UUID form, or any accepted `plans/<file>.md` spelling — to the record.
fn find_plan<'a>(planning: &'a [BossPlan], reference: &str) -> Option<&'a BossPlan> {
    let reference = reference.trim();
    if let Ok(id) = Uuid::parse_str(reference) {
        return planning
            .iter()
            .find(|plan| plan.id == id || plan.session_id == id);
    }
    let plan_file = normalize_plan_file(reference).ok()?;
    planning.iter().find(|plan| plan.plan_file == plan_file)
}

/// The mutable half of [`find_plan`] for bookkeeping operations.
fn plan_mut<'a>(state: &'a mut BossState, reference: &str) -> anyhow::Result<&'a mut BossPlan> {
    let index = state
        .planning
        .iter()
        .position(|plan| find_plan(std::slice::from_ref(plan), reference).is_some())
        .ok_or_else(|| anyhow!("unknown plan {reference}"))?;
    Ok(&mut state.planning[index])
}

/// Resolve a `plan`+`item` tag against the registry — the stored
/// `planId`/`itemId` pair, or the reason the tag is invalid.
fn resolve_plan_assignment(
    state: &BossState,
    reference: &str,
    item: Option<Uuid>,
) -> anyhow::Result<(Uuid, Option<Uuid>)> {
    let plan =
        find_plan(&state.planning, reference).ok_or_else(|| anyhow!("unknown plan {reference}"))?;
    if plan.terminal() {
        bail!(
            "plan {} is {}; reopen it to tag work",
            plan.plan_file,
            plan.outcome().label()
        );
    }
    let item = match item {
        Some(item) => {
            let entry = plan
                .items
                .iter()
                .find(|known| known.id == item)
                .ok_or_else(|| anyhow!("unknown work item {item} in plan {}", plan.plan_file))?;
            match entry.state {
                PlanItemState::ToDo => Some(item),
                state => bail!(
                    "work item \"{}\" in plan {} is {}; reopen it to tag work",
                    entry.title,
                    plan.plan_file,
                    state.label()
                ),
            }
        }
        None => None,
    };
    Ok((plan.id, item))
}

/// Stamp an approved plan: freeze time, outcome, and the approval audit
/// entry — always the user's act, since every finalization passes a
/// user-facing approval — and, when the caller declared one, the work
/// breakdown seeded from the document's course of work.
fn apply_plan_approval(
    plan: &mut BossPlan,
    items: Option<Vec<String>>,
    now: u64,
) -> anyhow::Result<()> {
    plan.finalized_at = Some(now);
    plan.outcome = Some(PlanOutcome::Approved);
    plan.history.push(PlanTransition {
        outcome: PlanOutcome::Approved,
        at: now,
        actor: PlanActor::User,
    });
    if let Some(items) = items {
        for title in &items {
            anyhow::ensure!(!title.trim().is_empty(), "work item titles cannot be empty");
        }
        // The doc is the source at approval — earlier drafts of the
        // breakdown drop to the struck tail rather than linger as
        // declared work the user never signed off on.
        let mut next: Vec<PlanItem> = items
            .into_iter()
            .map(|title| PlanItem {
                id: Uuid::new_v4(),
                title: title.trim().to_owned(),
                state: PlanItemState::ToDo,
                history: Vec::new(),
            })
            .collect();
        for mut item in std::mem::take(&mut plan.items) {
            if item.state != PlanItemState::Dropped {
                item.state = PlanItemState::Dropped;
                item.history.push(PlanItemTransition {
                    state: PlanItemState::Dropped,
                    at: now,
                    actor: PlanActor::User,
                });
            }
            next.push(item);
        }
        plan.items = next;
    }
    Ok(())
}

/// Canonical `plans/<name>.md` beneath the files root, from whatever the
/// caller sent — `auth.md`, `plans/auth.md`, `workspace/plans/auth.md`,
/// and the legacy `memory/plans/auth.md` all name the same document.
/// Nested subdirectories beneath `plans/` stay nested; traversal, absolute
/// paths, and non-Markdown names fail. Validation runs before
/// normalization so a `..` fails loudly instead of collapsing into an
/// unrelated plan name; the normalized-then-stripped order matches
/// `plan_file_frozen`, so every spelling of one document freezes together.
pub fn normalize_plan_file(raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    validate_relative(trimmed, false)?;
    let cleaned = normalize_plan_path(trimmed);
    let rest = cleaned
        .strip_prefix("memory/")
        .or_else(|| cleaned.strip_prefix("workspace/"))
        .unwrap_or(&cleaned);
    let rest = rest.strip_prefix("plans/").unwrap_or(rest);
    if rest.is_empty() || !rest.ends_with(".md") {
        bail!("plan files are named like `auth.md` under plans/");
    }
    Ok(format!("plans/{rest}"))
}

/// Curated first names employees draw randomly from, excluding held names.
const EMPLOYEE_NAMES: &[&str] = &[
    "Alden",
    "Ansel",
    "Blythe",
    "Celia",
    "Dorian",
    "Edith",
    "Elin",
    "Emery",
    "Estelle",
    "Flora",
    "Galen",
    "Hugo",
    "Ida",
    "Inez",
    "Ivo",
    "Leander",
    "Lenora",
    "Linus",
    "Lucian",
    "Maren",
    "Mavis",
    "Milo",
    "Nell",
    "Orson",
    "Otis",
    "Petra",
    "Rhea",
    "Rosalind",
    "Rufus",
    "Selma",
    "Soren",
    "Sylvie",
    "Thalia",
    "Thea",
    "Tobin",
    "Vera",
    "Willa",
    "Cleo",
    "Ada",
    "Ambrose",
    "Abigail",
    "Adelaide",
    "Agnes",
    "Alma",
    "Amara",
    "Amos",
    "Arthur",
    "Astrid",
    "Beatrice",
    "Beckett",
    "Benedict",
    "Bernadette",
    "Calder",
    "Calliope",
    "Cassian",
    "Cecily",
    "Clementine",
    "Conrad",
    "Cordelia",
    "Cosima",
    "Desmond",
    "Dorothea",
    "Eleanor",
    "Elias",
    "Eliza",
    "Emmeline",
    "Ephraim",
    "Etta",
    "Evelyn",
    "Felix",
    "Fern",
    "Finch",
    "Florence",
    "Frances",
    "Frederick",
    "Genevieve",
    "Georgia",
    "Greta",
    "Gwendolyn",
    "Harriet",
    "Hazel",
    "Heath",
    "Henrietta",
    "Isadora",
    "Isidore",
    "Jasper",
    "Josephine",
    "Julian",
    "Juniper",
    "Lavinia",
    "Lazarus",
    "Lillian",
    "Lottie",
    "Louisa",
    "Magnus",
    "Matilda",
    "Maude",
    "Maxwell",
    "Mirabel",
    "Nico",
    "Nina",
    "Noel",
    "Octavia",
    "Opal",
    "Oscar",
    "Penelope",
    "Percival",
    "Phoebe",
    "Quentin",
    "Quincy",
    "Ramona",
    "Reuben",
    "Rowan",
    "Sabine",
    "Silas",
    "Simone",
    "Sterling",
    "Tamsin",
    "Theodore",
    "Ulysses",
    "Valentina",
    "Victor",
    "Viola",
    "Vivian",
    "Wallace",
    "Wilfred",
    "Winifred",
    "Xanthe",
    "Yvette",
    "Zelda",
    "Zinnia",
    "Aurelia",
    "Basil",
    "Cyrus",
    "Delphine",
    "Evander",
    "Felicity",
    "Gideon",
    "Hollis",
    "Imogen",
    "Juno",
    "Kit",
    "Lydia",
    "Marcel",
    "Nadia",
    "Odette",
    "Peregrine",
    "Romy",
    "Sasha",
    "Tilda",
    "Una",
    "Violet",
    "Wesley",
    "Yara",
    "Zachary",
    "Alistair",
    "Briony",
    "Cora",
    "Daphne",
    "Edmund",
    "Freya",
    "Graham",
    "Iris",
    "Jonah",
    "Kieran",
    "Margot",
    "Nora",
    "Rafael",
    "Stella",
    "Thomas",
    "Wren",
    "Ari",
    "Bram",
    "Caspian",
    "Della",
    "Esme",
    "Faye",
    "Harlan",
    "Ivolette",
    "Lyle",
    "Mina",
    "Niles",
    "Rory",
    "Agatha",
    "Albert",
    "Alfred",
    "Althea",
    "Amalia",
    "Anton",
    "Antonia",
    "Arlo",
    "Aubrey",
    "Augustine",
    "Barnaby",
    "Bernice",
    "Bertram",
    "Blanche",
    "Bramwell",
    "Bridget",
    "Bruno",
    "Caleb",
    "Camille",
    "Carina",
    "Cedric",
    "Celeste",
    "Chester",
    "Clara",
    "Clarence",
    "Claude",
    "Colette",
    "Cornelius",
    "Cressida",
    "Dahlia",
    "Damian",
    "Dashiell",
    "Deborah",
    "Declan",
    "Delia",
    "Dinah",
    "Dominic",
    "Doris",
    "Duncan",
    "Edgar",
    "Edwina",
    "Eileen",
    "Eliot",
    "Eloise",
    "Elsa",
    "Elsie",
    "Emilia",
    "Emmett",
    "Enid",
    "Enzo",
    "Ernest",
    "Esther",
    "Ethel",
    "Eudora",
    "Eunice",
    "Ezra",
    "Ferdinand",
    "Fletcher",
    "Florian",
    "Francesca",
    "Franklin",
    "Frida",
    "Gabriel",
    "Gemma",
    "Geoffrey",
    "Gerald",
    "Gilbert",
    "Gloria",
    "Gordon",
    "Gregory",
    "Guinevere",
    "Gus",
    "Hannah",
    "Harold",
    "Harvey",
    "Hector",
    "Helena",
    "Herbert",
    "Herman",
    "Hester",
    "Horace",
    "Howard",
    "Ignatius",
    "Ilse",
    "Ingrid",
    "Ira",
    "Irene",
    "Irving",
    "Isaac",
    "Ivan",
    "Jacques",
    "Jerome",
    "Joan",
    "Jocelyn",
    "Judith",
    "Kathleen",
    "Kenneth",
    "Klaus",
    "Lambert",
    "Laurence",
    "Leah",
    "Leon",
    "Leonard",
    "Leopold",
    "Lester",
    "Lionel",
    "Lorena",
    "Lucille",
    "Luther",
    "Maeve",
    "Malcolm",
    "Margaret",
    "Marian",
    "Marina",
    "Marjorie",
    "Marlene",
    "Martin",
    "Matthias",
    "Mercy",
    "Millicent",
    "Minerva",
    "Miriam",
    "Morris",
    "Muriel",
    "Myrtle",
    "Nadine",
    "Nathaniel",
    "Nelson",
    "Nicola",
    "Nikolai",
    "Norma",
    "Obadiah",
    "Odessa",
    "Olive",
    "Oliver",
    "Olympia",
    "Omar",
    "Orville",
    "Oswald",
    "Otto",
    "Owen",
    "Pablo",
    "Palmer",
    "Patience",
    "Patrick",
    "Paul",
    "Pearl",
    "Philippa",
    "Phineas",
    "Phyllis",
    "Porter",
    "Prudence",
    "Randall",
    "Raphael",
    "Raymond",
    "Rebecca",
    "Regina",
    "Rex",
    "Rhett",
    "Rita",
    "Roland",
    "Rosamund",
    "Rose",
    "Rosemary",
    "Ross",
    "Roxana",
    "Rudolph",
    "Russell",
    "Ruth",
    "Sadie",
    "Salvador",
    "Samson",
    "Samuel",
    "Sebastian",
    "Seraphina",
    "Seymour",
    "Shirley",
    "Sibyl",
    "Sidney",
    "Solomon",
    "Sonia",
    "Stanley",
    "Susannah",
    "Sven",
    "Tabitha",
    "Tamara",
    "Tatiana",
    "Tessa",
    "Thaddeus",
    "Theodora",
    "Theresa",
    "Trudy",
    "Ursula",
    "Upton",
    "Valentine",
    "Vanessa",
    "Vernon",
    "Veronica",
    "Vincent",
    "Virgil",
    "Virginia",
    "Walter",
    "Wendell",
    "Wilbur",
    "Wilhelmina",
    "Winslow",
    "Wolfgang",
    "Woodrow",
    "Xavier",
    "Yolanda",
    "Yusuf",
    "Yvonne",
    "Zadie",
    "Zane",
    "Zora",
];

/// Bijective base-26 suffix: 1 → "A", 26 → "Z", 27 → "AA", and so on.
fn surname_suffix(mut value: usize) -> String {
    let mut suffix = String::new();
    while value > 0 {
        value -= 1;
        suffix.insert(0, (b'A' + (value % 26) as u8) as char);
        value /= 26;
    }
    suffix
}

/// Draw from a shuffled pool, preferring initials not held by the roster.
/// Retired names become available again; only a fully held pool requires a
/// suffix. The durable cursor also separates draws prepared before insertion.
fn employee_human_name<'a>(
    existing_names: impl IntoIterator<Item = &'a str>,
    cursor: &mut u64,
) -> String {
    static SHUFFLED_NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let names = SHUFFLED_NAMES.get_or_init(|| {
        let mut names = EMPLOYEE_NAMES.to_vec();
        // UUID v4 supplies random sort keys without another RNG dependency.
        names.sort_by_cached_key(|_| Uuid::new_v4());
        names
    });
    let existing_names = existing_names
        .into_iter()
        .map(|name| name.trim().to_lowercase())
        .collect::<std::collections::HashSet<_>>();
    let existing_initials = existing_names
        .iter()
        .filter_map(|name| name.as_bytes().first().map(u8::to_ascii_uppercase))
        .collect::<std::collections::HashSet<_>>();
    let len = names.len() as u64;
    for prefer_unused_initial in [true, false] {
        for step in 0..len {
            let index = ((*cursor % len) + step) % len;
            let candidate = names[index as usize];
            let unused_initial = candidate
                .as_bytes()
                .first()
                .is_some_and(|initial| !existing_initials.contains(&initial.to_ascii_uppercase()));
            if !existing_names.contains(&candidate.to_ascii_lowercase())
                && (!prefer_unused_initial || unused_initial)
            {
                *cursor = (*cursor).saturating_add(step + 1);
                return candidate.into();
            }
        }
    }

    let base = names[(*cursor % len) as usize];
    *cursor = (*cursor).saturating_add(1);
    let start = base
        .bytes()
        .fold(0u8, |acc, byte| acc.wrapping_mul(31).wrapping_add(byte))
        % 26;
    for step in 0..26u8 {
        let initial = (b'A' + (start + step) % 26) as char;
        let candidate = format!("{base} {initial}.");
        if !existing_names.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    for value in 27usize.. {
        let candidate = format!("{base} {}.", surname_suffix(value));
        if !existing_names.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    unreachable!("there is always an unused employee name suffix")
}

pub(crate) const COUNSEL_NAMES: [&str; 3] = ["Sage", "Clover", "Quinn"];
const BOSS_NAMES: [&str; 3] = ["Atlas", "Nova", "Orion"];

pub(crate) fn same_identity_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

pub(crate) fn employee_names(state: &BossState) -> impl Iterator<Item = &str> {
    state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .map(|employee| employee.identity.name.as_str())
}

fn leadership_names(state: &BossState) -> impl Iterator<Item = &str> {
    std::iter::once(state.identity.name.as_str()).chain(
        state
            .counsel
            .identity
            .iter()
            .map(|identity| identity.name.as_str()),
    )
}

fn validate_employee_name(state: &BossState, name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !leadership_names(state).any(|used| same_identity_name(used, name)),
        "name is already used by Boss or Counsel"
    );
    Ok(())
}

fn assign_employee_numbers(state: &mut BossState) -> anyhow::Result<()> {
    // Old ticket sequences can change on resume. Allocate once above the
    // high-water mark and persist alongside the other startup migrations.
    let mut assign = |employees: &mut [BossEmployee]| -> anyhow::Result<()> {
        for employee in employees.iter_mut().filter(|e| e.number.is_none()) {
            state.next_sequence = state
                .next_sequence
                .checked_add(1)
                .context("employee sequence exhausted")?;
            employee.number = Some(state.next_sequence);
        }
        Ok(())
    };
    assign(&mut state.employees)?;
    // Storage relies on Arc identity to retain untouched history verbatim.
    if state.retired_employees.iter().any(|e| e.number.is_none()) {
        assign(std::sync::Arc::make_mut(&mut state.retired_employees).as_mut_slice())?;
    }
    Ok(())
}

// Keep Boss's name. Move Counsel first so a Counsel-only collision can
// be repaired without changing the employee, even if the employee retired.
fn reconcile_identity_names(state: &mut BossState) {
    let boss_name = state.identity.name.clone();
    if let Some(identity) = state.counsel.identity.as_ref() {
        if same_identity_name(&boss_name, &identity.name)
            || employee_names(state).any(|name| same_identity_name(name, &identity.name))
        {
            let name = crate::counsel::available_counsel_name(state, identity.id);
            state
                .counsel
                .identity
                .as_mut()
                .expect("Counsel identity exists")
                .name = name;
            state.counsel.revision = state.counsel.revision.saturating_add(1);
        }
    }

    if !employee_names(state).any(|name| same_identity_name(name, &boss_name)) {
        return;
    }
    let mut reserved: Vec<String> = employee_names(state)
        .chain(leadership_names(state))
        .map(str::to_owned)
        .collect();
    for employee in state
        .employees
        .iter_mut()
        .chain(std::sync::Arc::make_mut(&mut state.retired_employees).iter_mut())
    {
        if same_identity_name(&employee.identity.name, &boss_name) {
            let name =
                employee_human_name(reserved.iter().map(String::as_str), &mut state.name_cursor);
            reserved.push(name.clone());
            employee.identity.name = name;
        }
    }
}

fn validate_name(name: &str) -> anyhow::Result<()> {
    if name.trim().is_empty() || name.chars().count() > 100 {
        bail!("name must contain 1–100 characters");
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(temporary);
        return Err(error.into());
    }
    Ok(())
}

/// A fresh install's provenance record: the seeded defaults are the
/// current shipped text, seen, and already on the latest revision.
fn current_persona_default_state(role: PersonaDefaultRole) -> PersonaDefaultState {
    let revision = shipped_persona_default(role).revision;
    PersonaDefaultState {
        starting_revision: Some(revision),
        reviewed_revision: Some(revision),
        seen_revision: revision,
        undo: None,
        proposal: None,
    }
}

/// The canonical persona record for a role — position in `personas`.
fn default_persona_index(state: &BossState, role: PersonaDefaultRole) -> Option<usize> {
    let id = state.default_persona_id(role)?;
    state.personas.iter().position(|persona| persona.id == id)
}

/// Upsert or replace a role's entry in the consolidated upgrade notice —
/// several upgrades collapse to the latest revision, and fresh content
/// re-arms delivery of an already-delivered notice.
fn push_persona_default_notice(state: &mut BossState, entry: PersonaDefaultNoticeEntry) {
    let notice = state
        .persona_default_notice
        .get_or_insert_with(|| PersonaDefaultNotice {
            updates: Vec::new(),
            delivered: false,
        });
    notice.updates.retain(|update| update.role != entry.role);
    notice.updates.push(entry);
    notice.delivered = false;
}

/// Resolve a role's open notice entry — reset, adoption, and keeping the
/// current text all mean the pending notice should stop reporting it.
fn clear_persona_default_notice(state: &mut BossState, role: PersonaDefaultRole) {
    if let Some(notice) = &mut state.persona_default_notice {
        notice.updates.retain(|update| update.role != role);
        if notice.updates.is_empty() {
            state.persona_default_notice = None;
        }
    }
}

fn persona_matches_seed(persona: &BossPersona, role: PersonaDefaultRole) -> bool {
    let seed = seeded_persona(persona.id, role);
    persona.name == seed.name
        && persona.markdown == seed.markdown
        && persona.pinned_files.is_empty()
        && persona.icon == seed.icon
        && persona.default_purpose == seed.default_purpose
        && persona.permissions.bucket_ids.is_empty()
        && persona.permissions.integration_ids.is_empty()
        && !persona.permissions.summon_employees
        && !persona.permissions.computer_use
}

fn persona_is_referenced(state: &BossState, id: Uuid) -> bool {
    state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .any(|employee| employee.persona_id == id)
}

// Canonical names win legacy collisions. Every other record keeps its ID,
// instructions and grants, and gets a deterministic, bounded unique name.
fn reconcile_persona_names(state: &mut BossState) {
    let mut used = HashSet::new();
    let order: Vec<usize> = (0..state.personas.len())
        .filter(|index| {
            state
                .persona_default_role(state.personas[*index].id)
                .is_some()
        })
        .chain((0..state.personas.len()).filter(|index| {
            state
                .persona_default_role(state.personas[*index].id)
                .is_none()
        }))
        .collect();
    // Reserve original names so suffixes cannot steal another saved name.
    let reserved: HashSet<String> = state
        .personas
        .iter()
        .map(|persona| persona.name.trim().to_lowercase())
        .collect();
    for index in order {
        let persona = &mut state.personas[index];
        let name = persona.name.trim().to_owned();
        if used.insert(name.to_lowercase()) {
            persona.name = name;
            continue;
        }
        let base: String = name.chars().take(80).collect();
        for suffix in 2.. {
            let candidate = format!("{base} ({suffix})");
            let key = candidate.to_lowercase();
            if !reserved.contains(&key) && used.insert(key) {
                persona.name = candidate;
                break;
            }
        }
    }
}

/// Align loaded state with this build's shipped persona defaults —
/// identifies the canonical Employee record, classifies each default's
/// provenance, adopts a newer shipped text into provably untouched saved
/// instructions, and queues the consolidated notice for the boss's next
/// natural turn. Runs on every load; idempotent when nothing changed.
fn reconcile_persona_defaults(state: &mut BossState) {
    // The canonical Employee persona predates stable identification:
    // documents written before the marker existed leave it unset. A
    // marker pointing at a deleted record is restored under the same id,
    // so employees still referencing it keep their assigned role.
    if state.employee_persona_id == Some(state.persona_id)
        || state.employee_persona_id.is_some_and(|id| {
            state
                .specialist_persona_ids
                .values()
                .any(|other| *other == id)
        })
    {
        // A corrupt marker can name the Boss persona or a canonical
        // specialist — the base is never the same record.
        state.employee_persona_id = None;
    }
    if let Some(id) = state
        .employee_persona_id
        .filter(|id| !state.personas.iter().any(|persona| persona.id == *id))
    {
        state.personas.push(BossPersona {
            default_purpose: None,
            id,
            name: "Employee".into(),
            markdown: shipped_persona_default(PersonaDefaultRole::Employee)
                .markdown
                .to_owned(),
            pinned_files: Vec::new(),
            permissions: PersonaPermissions::default(),
            icon: None,
        });
    }
    if state.employee_persona_id.is_none() {
        // Legacy candidates are every non-Boss, non-specialist record —
        // a canonical specialist already carries a shipped identity and
        // is never the base. A unique survivor
        // is unambiguous; among several, only one whose instructions
        // are built on a shipped Employee base identifies itself —
        // anything else stays `None` and waits on the human's explicit
        // choice in Persona settings rather than a positional or name
        // guess. While the marker is unset, employee dispatch and resume
        // fail closed and every candidate keeps identity and content.
        let candidates: Vec<Uuid> = state
            .personas
            .iter()
            .filter(|persona| {
                persona.id != state.persona_id
                    && !state
                        .specialist_persona_ids
                        .values()
                        .any(|id| *id == persona.id)
            })
            .map(|persona| persona.id)
            .collect();
        state.employee_persona_id = match candidates.as_slice() {
            [] => {
                // A document with no non-boss persona never had defaults
                // seeded — fabricate the record so reset and review
                // always have a target.
                let id = Uuid::new_v4();
                state.personas.push(BossPersona {
                    default_purpose: None,
                    id,
                    name: "Employee".into(),
                    markdown: shipped_persona_default(PersonaDefaultRole::Employee)
                        .markdown
                        .to_owned(),
                    pinned_files: Vec::new(),
                    permissions: PersonaPermissions::default(),
                    icon: None,
                });
                Some(id)
            }
            [only] => Some(*only),
            several => {
                let identifiable: Vec<Uuid> = several
                    .iter()
                    .copied()
                    .filter(|id| {
                        state
                            .personas
                            .iter()
                            .find(|persona| persona.id == *id)
                            .is_some_and(|persona| {
                                shipped_persona_prefix(
                                    PersonaDefaultRole::Employee,
                                    &persona.markdown,
                                )
                                .is_some()
                            })
                    })
                    .collect();
                match identifiable.as_slice() {
                    [only] => Some(*only),
                    _ => None,
                }
            }
        };
    }
    // Shipped specialist roles seed on first sight — including existing
    // installs — as ordinary persona records employees can select. A
    // custom persona with distinct instructions stays a custom persona;
    // lost markers recover only from text built on the shipped base —
    // the base alone or the base with an appended customization.
    let mut claimed: HashSet<Uuid> = [state.persona_id]
        .into_iter()
        .chain(state.employee_persona_id)
        .collect();
    for role in PersonaDefaultRole::SPECIALISTS.iter().copied() {
        // A corrupt marker can name a base record or another role's
        // record — each canonical role owns its own persona.
        if state
            .specialist_persona_ids
            .get(&role)
            .is_some_and(|id| claimed.contains(id))
        {
            state.specialist_persona_ids.remove(&role);
        }
        match state.specialist_persona_ids.get(&role).copied() {
            Some(id) => {
                claimed.insert(id);
                // The canonical record is restored under the same id so
                // employees still referencing it keep their assigned
                // role — the normalization pass below composes its
                // base and customization.
                if !state.personas.iter().any(|persona| persona.id == id) {
                    state.personas.push(seeded_persona(id, role));
                }
            }
            None => {
                let existing = state
                    .personas
                    .iter()
                    .find(|persona| {
                        !claimed.contains(&persona.id)
                            && shipped_persona_prefix(role, &persona.markdown).is_some()
                    })
                    .map(|persona| persona.id);
                let id = existing.unwrap_or_else(Uuid::new_v4);
                if existing.is_none() {
                    state.personas.push(seeded_persona(id, role));
                }
                state.specialist_persona_ids.insert(role, id);
                claimed.insert(id);
                if existing.is_none() {
                    *state.persona_defaults.get_mut(role) = current_persona_default_state(role);
                }
            }
        }
    }
    if !state.persona_defaults.purposes_seeded {
        for role in PersonaDefaultRole::SPECIALISTS {
            if let Some(persona) = state
                .specialist_persona_ids
                .get(role)
                .and_then(|id| state.personas.iter_mut().find(|persona| persona.id == *id))
            {
                if persona.default_purpose.is_none() {
                    persona.default_purpose = role.default_purpose();
                }
            }
        }
        state.persona_defaults.purposes_seeded = true;
    }
    // Only untouched, unreferenced seed copies are disposable. Referenced
    // copies keep their identities so even retired assignments remain valid.
    let removable: HashSet<Uuid> = state
        .personas
        .iter()
        .filter(|persona| {
            !claimed.contains(&persona.id)
                && !persona_is_referenced(state, persona.id)
                && PersonaDefaultRole::SPECIALISTS.iter().copied().any(|role| {
                    persona_matches_seed(persona, role)
                        && default_persona_index(state, role)
                            .is_some_and(|index| persona_matches_seed(&state.personas[index], role))
                })
        })
        .map(|persona| persona.id)
        .collect();
    state
        .personas
        .retain(|persona| !removable.contains(&persona.id));
    reconcile_persona_names(state);
    for role in PersonaDefaultRole::ALL.iter().copied() {
        let Some(index) = default_persona_index(state, role) else {
            continue;
        };
        let shipped = shipped_persona_default(role);
        let mut defaults = state.persona_defaults.get(role).clone();
        if defaults.seen_revision > shipped.revision {
            // A downgrade never replaces a newer saved baseline — the
            // text may be composed on a shipped revision this build does
            // not know, so decomposition cannot run safely.
            continue;
        }
        // The append-only model: canonical text is always the latest
        // shipped base with the human's customization appended beneath
        // it. Normalizing is idempotent — a first load migrates a
        // pre-composition document, an upgrade swaps the base under a
        // preserved customization, and a same-build load rewrites
        // nothing. Either way every byte of user-authored text survives
        // and no review gate applies.
        let saved = state.personas[index].markdown.clone();
        let normalized = compose_persona_default(role, &saved);
        let customized = normalized != shipped.markdown;
        let changed = normalized != saved;
        if changed {
            state.personas[index].markdown = normalized;
        }
        let upgrade = defaults.seen_revision != 0 && shipped.revision > defaults.seen_revision;
        defaults.seen_revision = defaults.seen_revision.max(shipped.revision);
        defaults.starting_revision = Some(shipped.revision);
        defaults.reviewed_revision = Some(shipped.revision);
        *state.persona_defaults.get_mut(role) = defaults;
        // The notice reports a base that actually moved — a first
        // classification against the installed revision stays quiet
        // unless normalization rewrote the text.
        if upgrade || changed {
            push_persona_default_notice(
                state,
                PersonaDefaultNoticeEntry {
                    role,
                    revision: shipped.revision,
                    adopted: true,
                    customized,
                },
            );
        }
    }
    // The pending notice reflects the current result: a role whose base
    // is already the latest shipped text asks for no review, and a
    // reported adoption only outlives its delivery.
    if let Some(notice) = &state.persona_default_notice {
        let delivered = notice.delivered;
        let mut updates = notice.updates.clone();
        updates.retain(|update| {
            let resolved = default_persona_index(state, update.role).is_some_and(|index| {
                shipped_persona_prefix(update.role, &state.personas[index].markdown).is_some_and(
                    |(revision, _)| revision == shipped_persona_default(update.role).revision,
                )
            });
            if !resolved {
                return true;
            }
            update.adopted && !delivered
        });
        state.persona_default_notice = if updates.is_empty() {
            None
        } else if updates.len() == notice.updates.len() {
            Some(notice.clone())
        } else {
            Some(PersonaDefaultNotice { updates, delivered })
        };
    }
}

/// One role's inspection record for the `personaDefault` op — shipped
/// text, revision labels, saved provenance, and computed comparisons.
fn persona_default_info(state: &BossState, role: PersonaDefaultRole) -> PersonaDefaultInfo {
    let shipped = shipped_persona_default(role);
    let defaults = state.persona_defaults.get(role);
    let persona = default_persona_index(state, role).map(|index| &state.personas[index]);
    let saved = persona.map(|persona| persona.markdown.as_str());
    let untouched = saved.and_then(|saved| shipped_persona_revision(role, saved));
    // The customization is whatever the saved text carries past the
    // current shipped base — text normalized under an older base was
    // recomposed on load, so a mismatched prefix is still the human's.
    let customization = saved.and_then(|saved| {
        let suffix = match shipped_persona_prefix(role, saved) {
            Some((_, suffix)) => suffix,
            None => saved,
        };
        (!suffix.trim().is_empty()).then(|| suffix.to_owned())
    });
    // A starting revision is only as good as the catalog entry behind
    // it — an unrecognized label collapses to "unknown" rather than
    // pointing at a comparison that cannot exist.
    let starting = defaults.starting_revision.and_then(|revision| {
        shipped_persona_revisions(role)
            .iter()
            .find(|entry| entry.revision == revision)
            .map(|entry| (revision, entry.markdown))
    });
    PersonaDefaultInfo {
        role,
        persona_id: persona.map(|persona| persona.id),
        name: persona.map(|persona| persona.name.clone()),
        saved_markdown: saved.map(str::to_owned),
        using_latest: saved == Some(shipped.markdown),
        untouched: untouched.is_some(),
        customization,
        starting_revision: starting.map(|(revision, _)| revision).or(untouched),
        starting_markdown: starting.map(|(_, markdown)| markdown.to_owned()),
        reviewed_revision: defaults.reviewed_revision,
        seen_revision: defaults.seen_revision,
        shipped_revision: shipped.revision,
        shipped_markdown: shipped.markdown.to_owned(),
        saved_diff: saved.and_then(|saved| instruction_diff(saved, shipped.markdown)),
        shipped_diff: starting
            .and_then(|(_, baseline)| instruction_diff(baseline, shipped.markdown)),
        update_pending: state.persona_default_notice.as_ref().is_some_and(|notice| {
            notice
                .updates
                .iter()
                .any(|update| update.role == role && !update.adopted)
        }),
        undo_applies: defaults
            .undo
            .as_ref()
            .is_some_and(|undo| saved == Some(undo.applied_markdown.as_str())),
        undo: defaults.undo.clone(),
        proposal: defaults.proposal.clone(),
        proposal_stale: defaults
            .proposal
            .as_ref()
            .is_some_and(|proposal| saved != Some(proposal.baseline_markdown.as_str())),
    }
}

/// The notice text delivered into the boss's next turn — what updated
/// automatically and whose appended customization rode along.
fn persona_default_notice_text(notice: &PersonaDefaultNotice) -> String {
    let mut text = String::from("Goddard's shipped persona default instructions changed.");
    for update in &notice.updates {
        let role = update.role.label();
        if update.adopted && update.customized {
            text.push_str(&format!(
                " {role} adopted shipped revision {} automatically — the saved customization was preserved beneath the new default.",
                update.revision
            ));
        } else if update.adopted {
            text.push_str(&format!(
                " {role} instructions were untouched and adopted shipped revision {} automatically.",
                update.revision
            ));
        } else {
            text.push_str(&format!(
                " {role} instructions have a newer shipped revision {} — the saved text was kept because it is customized or of unknown origin.",
                update.revision
            ));
        }
    }
    text.push_str(
        " Inspect the defaults with the `personaDefault` operation (`inspect` returns full \
         shipped texts, revision labels, saved↔shipped diffs, and each preserved \
         customization) or point the human at the Personas settings page. This notice \
         does not interrupt active work.",
    );
    text
}

/// A freshly seeded canonical record — shipped instructions, the role's
/// display name and default icon, and no grants: role selection never
/// implies permission.
fn seeded_persona(id: Uuid, role: PersonaDefaultRole) -> BossPersona {
    BossPersona {
        default_purpose: role.default_purpose(),
        id,
        name: role.label().into(),
        markdown: shipped_persona_default(role).markdown.to_owned(),
        pinned_files: Vec::new(),
        permissions: PersonaPermissions::default(),
        icon: role.default_icon(),
    }
}

pub(crate) fn chat_reply_context(
    state: &BossState,
    target: waku_protocol::boss_chat::ReplyTarget,
) -> anyhow::Result<String> {
    use waku_protocol::boss_chat::EventContent;
    anyhow::ensure!(
        state
            .chat_appearances
            .iter()
            .any(|row| { row.id == target.appearance_id && row.event_id == target.event_id }),
        "Boss Chat reply target is unavailable"
    );
    let text = if let Some(prompt) = state.chat_prompts.iter().find(|p| p.id == target.event_id) {
        &prompt.text
    } else {
        let event = state
            .chat_events
            .iter()
            .find(|event| event.id == target.event_id)
            .context("Boss Chat reply event is unavailable")?;
        match &event.content {
            EventContent::Answer { text, .. } | EventContent::Outcome { text, .. }
                if event.content.is_proposal() => return Ok(text.clone()),
            EventContent::Answer { text, .. }
            | EventContent::Blocker { text, .. }
            | EventContent::Decision { text }
            | EventContent::Outcome { text, .. }
            | EventContent::Planning { text, .. } => text,
            EventContent::Deliverable { deliverable_id } => {
                &state
                    .deliverables
                    .iter()
                    .find(|item| item.id == *deliverable_id)
                    .context("Boss Chat deliverable is unavailable")?
                    .name
            }
        }
    };
    Ok(waku_protocol::model::truncate_chars(text, 4_000))
}

pub(crate) fn chat_reply_excerpt(state: &BossState, event_id: Uuid) -> Option<String> {
    use waku_protocol::boss_chat::{EventContent, reply_preview};

    let text = if let Some(message) = state.chat_timeline.messages.get(&event_id) {
        if message.hidden {
            return None;
        }
        message.visible_content()
    } else if let Some(prompt) = state.chat_prompts.iter().find(|prompt| prompt.id == event_id) {
        &prompt.text
    } else {
        let event = state.chat_events.iter().find(|event| event.id == event_id)?;
        match &event.content {
            EventContent::Answer { text, .. }
            | EventContent::Blocker { text, .. }
            | EventContent::Decision { text }
            | EventContent::Outcome { text, .. }
            | EventContent::Planning { text, .. } => text,
            EventContent::Deliverable { deliverable_id } => &state.deliverables.iter()
                .find(|item| item.id == *deliverable_id)?.name,
        }
    };
    Some(reply_preview(text))
}

fn fresh_state() -> BossState {
    let id = Uuid::new_v4();
    let persona_id = Uuid::new_v4();
    let employee_id = Uuid::new_v4();
    let names = BOSS_NAMES;
    let specialist_ids: BTreeMap<PersonaDefaultRole, Uuid> = PersonaDefaultRole::SPECIALISTS
        .iter()
        .copied()
        .map(|role| (role, Uuid::new_v4()))
        .collect();
    let mut personas = vec![
        seeded_persona(employee_id, PersonaDefaultRole::Employee),
        BossPersona {
            default_purpose: None,
            id: persona_id,
            name: "Boss".into(),
            markdown: shipped_persona_default(PersonaDefaultRole::Boss)
                .markdown
                .into(),
            pinned_files: Vec::new(),
            permissions: PersonaPermissions {
                summon_employees: true,
                ..Default::default()
            },
            icon: None,
        },
    ];
    personas.extend(
        PersonaDefaultRole::SPECIALISTS
            .iter()
            .copied()
            .map(|role| seeded_persona(specialist_ids[&role], role)),
    );
    let mut persona_defaults = PersonaDefaultsState::default();
    for &role in PersonaDefaultRole::ALL {
        *persona_defaults.get_mut(role) = current_persona_default_state(role);
    }
    BossState {
        counsel: Default::default(),
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        employee_prompt_controls: Default::default(),
        identity: BossIdentity {
            id,
            name: names[id.as_bytes()[0] as usize % names.len()].into(),
            avatar_seed: id.to_string(),
            avatar_style: Default::default(),
        },
        persona_id,
        employee_persona_id: Some(employee_id),
        specialist_persona_ids: specialist_ids,
        persona_defaults,
        persona_default_notice: None,
        session_id: None,
        personas,
        employees: Vec::new(),
        retired_employees: Default::default(),
        deliverables: Vec::new(),
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        goals_viewed_at: None,
        resource_policy: BossResourcePolicy::default(),
        next_sequence: 0,
        next_event_id: 0,
        name_cursor: 0,
        outbox: Vec::new(),
        waves: Vec::new(),
        wave_outbox: Vec::new(),
        chains: Vec::new(),
        revision: 0,
    }
}

fn disabled_state() -> BossState {
    BossState {
        counsel: Default::default(),
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        employee_prompt_controls: Default::default(),
        identity: BossIdentity {
            id: Uuid::nil(),
            name: String::new(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        persona_id: Uuid::nil(),
        employee_persona_id: None,
        specialist_persona_ids: BTreeMap::new(),
        persona_defaults: PersonaDefaultsState::default(),
        persona_default_notice: None,
        session_id: None,
        personas: Vec::new(),
        employees: Vec::new(),
        retired_employees: Default::default(),
        deliverables: Vec::new(),
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        goals_viewed_at: None,
        resource_policy: BossResourcePolicy::default(),
        next_sequence: 0,
        next_event_id: 0,
        name_cursor: 0,
        outbox: Vec::new(),
        waves: Vec::new(),
        wave_outbox: Vec::new(),
        chains: Vec::new(),
        revision: 0,
    }
}

#[cfg(test)]
mod persona_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
