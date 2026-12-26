//! Desktop control plane for daemon-owned Boss roles.
use super::annotations::{
    annotation_bubble_content, annotation_display_content, annotation_prompt_prefix,
};
use super::boss_moods::AVATAR_SOURCE_SIZE;
use super::sessions::session_archivable;
use super::*;
use crate::ui::ActivationExt;
use waku_client::boss::{
    BossEmployee, BossFile, BossIdentity, BossOperation, BossPersona, BossPersonaUpsert,
    BossResult, BossState, MemoryOperation, PersonaDefaultAction, PersonaDefaultRole,
    PersonaInstructionLayer, PersonaPermissions, instruction_diff, shipped_persona_default,
    shipped_persona_prefix, shipped_persona_revision,
};
use waku_client::{DaemonClient, DaemonKey};
use waku_protocol::boss::AvatarStyle;
use waku_protocol::boss_chat::ChatViewport;
use waku_protocol::chains::{
    ChainControl, ChainOperation, ChainStatus, ChainStep, EmployeeChain, StepStatus,
};
use waku_protocol::custom_commands::CustomCommandIcon;
mod avatars;
mod deliverables;
mod history_search;
mod instruction_pins;
mod presentation;
mod sidebar_rows;
mod submission;

use avatars::{AvatarFaces, GazeFaces, gaze_eye_frame};
use deliverables::boss_deliverable_rows;
pub(super) use deliverables::{DeliverableActivationAction, deliverable_activation_action};
use history_search::BossHistorySearch;
pub(super) use presentation::boss_button;
use presentation::{boss_empty_state, boss_input};
#[cfg(test)]
pub(crate) use sidebar_rows::job_title_icon_paths;
pub(super) use sidebar_rows::{
    BOSS_EMPLOYEE_AVATAR, BOSS_EMPLOYEE_ROW_HEIGHT, boss_employee_avatar_element,
    boss_employee_row_element, boss_sidebar_label, job_title_icon,
};
use sidebar_rows::{boss_employee_plan_chips, boss_queue_detail};
use submission::ChatRetryPayload;
pub(super) use submission::{
    BossCommand, BossCommandContext, ComposerTarget, employee_composer_interaction,
};

fn employee_attention_is_unread(employee: &BossEmployee) -> bool {
    employee.needs_attention
        && employee.expired()
        && employee.attention_viewed_at.is_none_or(|viewed_at| {
            employee
                .expired_at
                .is_some_and(|expired_at| viewed_at < expired_at)
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BossTab {
    Memory,
    Personas,
    Employees,
    Plans,
    Deliverables,
    Instructions,
    Chains,
}

/// One original note in the unified Memory Records feed — the daemon's
/// `Feed` record carries the note's stable identity and text plus its
/// provenance: bucket label and resolved project association. Summaries
/// never appear; the feed lists originals only.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryFeedRecord {
    /// The note's bucket-local stable id — `"{sequence}-{digest}"`.
    pub(super) id: String,
    pub(super) bucket_id: String,
    /// The owning bucket's display name — a provenance label, not a filter.
    pub(super) bucket: String,
    pub(super) sequence: u64,
    pub(super) text: String,
    pub(super) created_at: u64,
    /// `None` — the bucket is confirmed to have no project association, the
    /// feed's "No project" grouping.
    pub(super) project: Option<MemoryFeedProject>,
}

/// The record's repository association, keyed on the project bucket id so
/// every worktree of one repository collapses to a single project choice.
/// `name` resolves through the project catalog — `None` when nothing does,
/// the feed's "Unknown project" grouping.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryFeedProject {
    pub(super) key: String,
    pub(super) name: Option<String>,
}

impl MemoryFeedRecord {
    /// The row's stable identity — note ids are only unique inside their
    /// bucket.
    fn key(&self) -> String {
        format!("{}/{}", self.bucket_id, self.id)
    }
}

/// The Memory section's project choice — `All` is the default. The rest
/// match the plan's association groups; `Bucket` keys on the repository's
/// shared bucket id so one repository's worktrees stay a single choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum MemoryProjectFilter {
    #[default]
    All,
    /// Records in buckets confirmed to have no project association.
    NoProject,
    /// Records in project buckets no catalog project resolves to.
    Unknown,
    /// One repository's shared bucket — its resolved project label shows.
    Bucket(String),
}

/// How many filtered records a fresh feed view reveals — the "show more"
/// footer pages the rest in this many at a time.
const MEMORY_FEED_PAGE: usize = 50;

/// Text longer than this — or spanning more lines than the clamp shows —
/// gets the accessible expansion control rather than rendering in full.
const MEMORY_EXPAND_CHARS: usize = 480;
const MEMORY_EXPAND_LINES: usize = 6;

/// One host's unified Memory Records feed — the whole accessible corpus
/// plus its browse state. `records` keep the daemon's newest-first order;
/// filtering and paging never reorder them.
pub(super) struct MemoryFeed {
    pub(super) records: Vec<MemoryFeedRecord>,
    /// A response has landed — distinguishes "loading" from "failed before
    /// anything arrived".
    pub(super) loaded: bool,
    /// The daemon clock time the last applied feed was fetched — a
    /// transcript memory card only trusts "absent means removed" when the
    /// feed is this fresh.
    refreshed_at: Option<u64>,
    /// A request is in flight or parked behind another boss operation.
    loading: bool,
    /// The last failure — records already on screen stay beside it.
    error: Option<String>,
    /// How many filtered rows the list reveals — "show more" grows it.
    visible: usize,
    /// Record keys whose full text is expanded.
    expanded: HashSet<String>,
    /// A refresh that found only newer records, held until the user
    /// activates "New memories available" — applying it directly would
    /// shift whatever row is being read.
    pending_refresh: Vec<MemoryFeedRecord>,
    /// The project filter cleared itself because its choice left the feed —
    /// surfaced until the next browse action.
    filter_notice: Option<String>,
}

impl Default for MemoryFeed {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            loaded: false,
            refreshed_at: None,
            loading: false,
            error: None,
            visible: MEMORY_FEED_PAGE,
            expanded: HashSet::new(),
            pending_refresh: Vec::new(),
            filter_notice: None,
        }
    }
}

/// Whether a record survives the feed's combined search and project
/// filtering — the trimmed lowercase query matches text, bucket label, and
/// resolved project name.
fn memory_record_matches(
    record: &MemoryFeedRecord,
    query: &str,
    filter: &MemoryProjectFilter,
) -> bool {
    let in_project = match filter {
        MemoryProjectFilter::All => true,
        MemoryProjectFilter::NoProject => record.project.is_none(),
        MemoryProjectFilter::Unknown => record
            .project
            .as_ref()
            .is_some_and(|project| project.name.is_none()),
        MemoryProjectFilter::Bucket(key) => record
            .project
            .as_ref()
            .is_some_and(|project| project.key == *key),
    };
    if !in_project || query.is_empty() {
        return in_project;
    }
    record.text.to_lowercase().contains(query)
        || record.bucket.to_lowercase().contains(query)
        || record
            .project
            .as_ref()
            .and_then(|project| project.name.as_deref())
            .is_some_and(|name| name.to_lowercase().contains(query))
}

/// The project filter's choices — alphabetical resolved projects first,
/// then the two pseudo-entries, each offered only while records represent
/// it. `All projects` itself is rendered by the caller.
fn memory_project_options(records: &[MemoryFeedRecord]) -> Vec<(MemoryProjectFilter, String)> {
    let mut options: Vec<(MemoryProjectFilter, String)> = Vec::new();
    let mut has_none = false;
    let mut has_unknown = false;
    for record in records {
        match &record.project {
            None => has_none = true,
            Some(project) if project.name.is_none() => has_unknown = true,
            Some(project) => {
                let name = project.name.clone().unwrap_or_default();
                if !options.iter().any(|(filter, _)| {
                    matches!(filter, MemoryProjectFilter::Bucket(key) if *key == project.key)
                }) {
                    options.push((MemoryProjectFilter::Bucket(project.key.clone()), name));
                }
            }
        }
    }
    options.sort_by(|(_, a), (_, b)| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    if has_none {
        options.push((
            MemoryProjectFilter::NoProject,
            tr!("project.no_project_name"),
        ));
    }
    if has_unknown {
        options.push((MemoryProjectFilter::Unknown, tr!("sidebar.unknown_project")));
    }
    options
}

/// The feed row's compact creation age — `now`, `5m`, `2h`, `3d`.
pub(super) fn memory_record_age(seconds: u64) -> String {
    match seconds {
        0..=59 => tr!("boss.memory_now"),
        60..=3_599 => tr!("sidebar.minutes_ago", count = seconds / 60),
        3_600..=86_399 => tr!("sidebar.hours_ago", count = seconds / 3_600),
        _ => tr!("sidebar.days_ago", count = seconds / 86_400),
    }
}

/// The feed row's exact creation time for the timestamp tooltip.
fn memory_record_exact_time(at: u64) -> String {
    chrono::DateTime::from_timestamp(at as i64, 0)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%b %-d, %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

// Build once per Boss document update, outside transcript rendering.
fn employee_check_text(ticket: &waku_protocol::boss::SummonTicket) -> (SharedString, bool) {
    let mut lines = Vec::new();
    if ticket
        .checks
        .last()
        .is_none_or(|check| check.generation != ticket.generation)
    {
        lines.push(format!(
            "Requested {} · {} · {} · Auto unverified",
            ticket.provider.display_name(),
            ticket.model,
            ticket
                .reasoning_effort
                .as_deref()
                .unwrap_or("default effort")
        ));
    }
    for check in ticket.checks.iter().rev() {
        let time = memory_record_exact_time(check.checked_at);
        lines.push(format!(
            "{} · Requested {} · {} · {}",
            time,
            check.provider.display_name(),
            check.model,
            check.effort.as_deref().unwrap_or("default effort")
        ));
        if let Some(runtime) = &check.verified {
            let limits = if check.read_only {
                "Read only"
            } else {
                "Workspace writes"
            };
            lines.push(format!(
                "Auto verified by {} · {} · {} · {} · {}",
                runtime.source,
                runtime.provider.display_name(),
                runtime.model,
                runtime.effort,
                limits
            ));
            lines.push(format!(
                "{} · {} @ {}",
                check.project,
                check.base.as_deref().unwrap_or("HEAD"),
                runtime.revision
            ));
            lines.push(format!("{} · {}", runtime.managed_id, runtime.workspace));
            if !check.read_only {
                let evidence =
                    |sha: &Option<String>| sha.clone().unwrap_or_else(|| "unconfirmed".into());
                lines.push(format!(
                    "Committed {} · Submitted {} · Landed {}",
                    evidence(&runtime.committed),
                    evidence(&runtime.submitted),
                    evidence(&runtime.landed)
                ));
            }
        }
        if let Some(reason) = &check.blocked {
            lines.push(format!("Blocked · {reason}"));
        }
    }
    let blocked = ticket
        .checks
        .last()
        .is_some_and(|check| check.generation == ticket.generation && check.blocked.is_some());
    (lines.join("\n").into(), blocked)
}

/// The Employees section's roster views — active work is running and
/// queued together; history is the finished roster plus retired records.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum BossEmployeesView {
    #[default]
    Active,
    History,
}

/// The Plans section's document filter. Approved plans keep their record
/// after the planning session archives; an archived session on an
/// unfinished draft is what Archived means here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum BossPlansFilter {
    #[default]
    Active,
    Approved,
    Archived,
}

/// The Deliverables library's record filter — the sidebar's recency
/// window does not apply; every published record lists under one of
/// these.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum BossDeliverablesFilter {
    /// Live rows — everything the record does not hide: dormant and
    /// archived records list under their own filters.
    #[default]
    All,
    Pinned,
    Dormant,
    Archived,
}

#[derive(Default)]
pub(super) struct BossChatReading {
    pub session: Option<Uuid>,
    pub revision: Option<u64>,
    pub marker: Option<Uuid>,
    pub desired: Option<Uuid>,
    pub opening_landing: Option<Uuid>,
    pub top: usize,
    pub wheel: Option<Instant>,
    pub scrollbar_input_revision: u64,
    pub indexed_state: Option<(DaemonKey, u64, usize)>,
    pub appearances: HashMap<Uuid, usize>,
    pub replied: HashSet<Uuid>,
    pub expanded_quotes: HashSet<Uuid>,
    pub incoming: HashSet<Uuid>,
    pub unread: std::collections::BTreeSet<(usize, Uuid)>,
    pub coordinators: Vec<(Uuid, usize)>,
    pub latest_plan_events: HashMap<Uuid, Uuid>,
    pub revised_plan_events: HashSet<Uuid>,
    pub deliverable_completions: HashSet<Uuid>,
    pub events: HashMap<Uuid, usize>,
    pub prompts: HashMap<Uuid, usize>,
    pub request_turns: HashMap<Uuid, usize>,
    pub started_outcomes: HashMap<Uuid, Vec<usize>>,
}

#[derive(Default)]
pub(super) struct BossChatViewportDelivery {
    pub(super) desired: Option<(DaemonKey, ChatViewport)>,
    // A timed-out write can still have reached the daemon. Keep its connection
    // until a clear succeeds or that connection goes away.
    owner: Option<(DaemonKey, DaemonClient)>,
    pub(super) acknowledged: Option<ChatViewport>,
    busy: bool,
    pub(super) failures: u32,
}

pub(super) struct BossUi {
    pub states: HashMap<DaemonKey, BossState>,
    pub(super) chat_reading: BossChatReading,
    pub(super) transcript_task_count: Cell<usize>,
    pub(super) chat_workers: HashMap<DaemonKey, HashSet<Uuid>>,
    pub(super) chat_working_since: HashMap<DaemonKey, u64>,
    deferred_chat_refresh: Option<Uuid>,
    pub(super) chat_viewport: BossChatViewportDelivery,
    pub(super) chat_retries_in_flight: HashSet<Uuid>,
    chat_retry: HashMap<DaemonKey, Vec<(Uuid, ChatRetryPayload)>>,
    pub(super) reply_drafts: HashMap<DaemonKey, (waku_protocol::boss_chat::ReplyTarget, String)>,
    /// Recommendation ids whose "Message to Boss" disclosure is expanded —
    /// view state only, the cards live inline in transcript rows.
    pub(super) counsel_review_expanded: HashMap<Uuid, u64>,
    pin_rows: HashMap<(DaemonKey, Uuid), waku_protocol::instruction_pins::InstructionPin>,
    pin_scope_labels: HashMap<(DaemonKey, Uuid), String>,
    pin_history: HashSet<DaemonKey>,
    pin_editor: Option<instruction_pins::InstructionPinEditor>,
    pub chat_page_loading: HashSet<DaemonKey>,
    pub chat_page_failed: HashSet<DaemonKey>,
    pub chat_history: HashMap<DaemonKey, super::boss_history::BossChatHistory>,
    /// Scoped to building one archived row; composer and callbacks keep the live owner.
    pub history_render_session: Cell<Option<Uuid>>,
    pub(super) outcome_rows: HashMap<DaemonKey, Arc<Vec<BossOutcomeRow>>>,
    /// The Goals panel's single virtualized scroll surface. Fold and history
    /// choices are honored per Boss daemon across snapshots.
    pub(super) goals_list: ListState,
    pub(super) commits: super::boss_commits::BossCommits,
    pub(super) goals_scrollbar: Rc<ScrollbarState>,
    pub(super) goals_list_owner: Option<DaemonKey>,
    pub(super) goals_signature: Option<u64>,
    pub(super) goals_reveal: Option<(DaemonKey, Uuid)>,
    /// Selected project per Tasks host; no entry means all projects.
    pub(super) goals_project: HashMap<DaemonKey, Uuid>,
    /// Normalized title query, mirrored from the search input on edits.
    pub(super) goals_query: String,
    pub(super) task_handoffs: HashMap<DaemonKey, super::boss_task_handoffs::TaskHandoffView>,
    pub(super) goals_collapsed: HashSet<(DaemonKey, BossGoalSection)>,
    /// Daemons whose Pending section was seeded collapsed — the fold is a
    /// first-visit default; toggles after that win freely.
    pub(super) goals_collapsed_seeded: HashSet<DaemonKey>,
    /// Sections whose age-folded rows the user revealed — honored per Boss
    /// daemon and section across snapshots.
    pub(super) goals_history_expanded: HashSet<(DaemonKey, BossGoalSection)>,
    /// Outcome rows the user opened for assignment detail — honored per
    /// Boss daemon across snapshots and section moves.
    pub(super) goals_row_expanded: HashSet<(DaemonKey, Uuid)>,
    /// A stable focus handle per focusable Goals item — outcome row,
    /// expanded attempt entry, or section header — keyed by each item's
    /// stable id. A row changing sections remounts between the two
    /// virtualized lists; sharing one handle keeps `Window`'s focus on
    /// the same element across the move, and seeding it into the list's
    /// item records keeps a focused item rendering while it sits outside
    /// the painted range. Handles are pruned as items leave the panel.
    pub(super) goals_focus_handles: HashMap<(DaemonKey, String), FocusHandle>,
    pub projects: HashMap<Uuid, Project>,
    pub hosts: Vec<DaemonKey>,
    pub managed: HashSet<Uuid>,
    pub request_sessions: HashSet<Uuid>,
    /// Rotated Boss chats: retired session id → replacement session id.
    /// Composer draft keys resolve through this so a swap mid-draft re-keys
    /// the slot instead of stranding the text on the archived row, and
    /// submissions armed before the swap retarget to the live chat.
    pub(super) rotated_chat_drafts: HashMap<Uuid, Uuid>,
    pub identities: HashMap<Uuid, BossIdentity>,
    /// Cached `ListBuckets` replies per daemon — the `@` mention pool's
    /// memory-bucket source. Fetched lazily the first time a boss surface's
    /// pool is drawn; a daemon that never answers simply lists none.
    pub(super) buckets: HashMap<DaemonKey, Rc<Vec<BossBucketRef>>>,
    /// Daemons a bucket pull is already in flight for — interior-mutable so
    /// the render-path pool draw can arm a fetch without `&mut self`.
    pub(super) buckets_requested: RefCell<HashSet<DaemonKey>>,
    /// The `memory/` tree listing per daemon — the `@` mention pool's
    /// memory-file source, fetched with the same lazy one-shot rule as
    /// `buckets`.
    pub(super) memory_files: HashMap<DaemonKey, Rc<Vec<BossFile>>>,
    /// Daemons a memory-tree pull is already in flight for.
    pub(super) memory_files_requested: RefCell<HashSet<DaemonKey>>,
    pub(super) employee_checks: HashMap<Uuid, (SharedString, bool)>,
    pub(super) job_titles: HashMap<Uuid, String>,
    pub(super) employee_icons: HashMap<Uuid, Option<CustomCommandIcon>>,
    pub active: HashMap<DaemonKey, Vec<Uuid>>,
    pub working: HashSet<Uuid>,
    pub employee_purposes: HashMap<Uuid, waku_protocol::boss::EmployeePurpose>,
    pub expired: HashSet<Uuid>,
    /// Employees wearing the user-attention unread marker right now:
    /// flagged at summon or by hand, expired, and not viewed since that
    /// expiry. Rebuilt with every Boss snapshot; the row reads membership
    /// here instead of rescanning employee records while rendering.
    pub attention: HashSet<Uuid>,
    workspace_transitions: HashSet<Uuid>,
    /// Queued employees' wait reason, keyed by session id — the sidebar row
    /// and summon card read membership here to wear a pending state instead
    /// of the finished/idle look an unstarted shell session would give them.
    pub(super) queued: HashMap<Uuid, String>,
    /// Employees mid-dispatch: the slot is granted but the provider has not
    /// started, so the shell can still read Idle — the row shows a starting
    /// spinner until the Working lifecycle lands.
    pub(super) dispatching: HashSet<Uuid>,
    /// Resolved ticket target for queued and dispatching employees, keyed by
    /// session id so sidebar and summon rows can reveal it without rescanning
    /// every Boss snapshot while rendering.
    pub(super) queued_model_targets:
        HashMap<Uuid, (DaemonKey, ProviderKind, String, Option<String>)>,
    /// A `startNow` press the daemon has not answered or broadcast yet — the
    /// queued card commits to "Starting" on this alone so a second click can
    /// never double-send. Entries retire on the reply and on the next state
    /// that either carries the force flag or drops the ticket's queue seat.
    pub(super) start_now_pending: HashSet<Uuid>,
    pub recent: HashMap<DaemonKey, Vec<Uuid>>,
    pub sidebar_idle_visible: HashMap<DaemonKey, usize>,
    /// The Errands group's own finished-employee reveal count — the same
    /// "name finished ago" fold as `sidebar_idle_visible`, kept per section
    /// so one group's expansion never reveals the other's tail.
    pub sidebar_errand_idle_visible: HashMap<DaemonKey, usize>,
    /// Legacy Employees keeps its own finished-tail reveal counter.
    pub sidebar_employee_idle_visible: HashMap<DaemonKey, usize>,
    /// The deliverable a sidebar click armed the composer with: the next main-
    /// composer submission commands the boss with this file attached.
    /// Cleared by a send or any landing that is not re-arming it — the
    /// `pending_deliverable` half carries it across its own navigation.
    pub command_deliverable: Option<(DaemonKey, Uuid)>,
    /// Per-daemon destination picks off the composer's target chip: the
    /// employee session id sends land on directly, keyed by the boss that
    /// owns the employee so a pick under one boss never reroutes
    /// another's. Absent means the armed command's default — the boss
    /// chat. Session ids keep a pick stable across roster reorders.
    pub(super) composer_targets: HashMap<DaemonKey, Uuid>,
    /// Explicit Boss -> Employee switches made inside that employee's chat.
    pub(super) employee_composer_interactions: HashMap<DaemonKey, Uuid>,
    /// Keep the submission identity through a lost reply and restored draft.
    pub(super) employee_composer_submissions:
        HashMap<Uuid, (Uuid, String, waku_client::AgentPromptDelivery)>,
    /// The deliverable whose row click is still navigating to its task page —
    /// the boss chat. Session activation clears `command_deliverable` as stale
    /// context, so the click parks its deliverable here and the finish reapplies
    /// the arm once the boss chat is on screen. The flag is whether the
    /// landing should write a history entry: a fresh row click pushes the
    /// page from its original surface; a back/forward hop restoring it
    /// must not re-push. The final field retains that original surface
    /// across activation of the boss chat underneath the preview.
    pub pending_deliverable: Option<(DaemonKey, Uuid, bool, Option<NavigationLocation>)>,
    /// The deliverable whose preview page covers the boss chat's transcript: a
    /// previewable file's own page rather than a panel off the chat. Lives
    /// and dies with `command_deliverable` — the same arm brands the composer's
    /// boss chip and roots the page's file at the deliverable's directory.
    pub deliverable_page: Option<(DaemonKey, Uuid)>,
    /// Markdown list offsets for preview pages, scoped to the owning daemon
    /// and deliverable so opening another file cannot inherit this position.
    pub(super) deliverable_page_scroll: HashMap<(DaemonKey, Uuid), ListState>,
    pub revision: u64,
    pub page: Option<(DaemonKey, BossTab)>,
    last_section: HashMap<DaemonKey, BossTab>,
    /// The Plans tab's selected plan — a `BossState.planning` record's
    /// session id, resolved against the live state at render. Kept per
    /// host so a second daemon's page restores its own selection.
    plans_selected: HashMap<DaemonKey, Uuid>,
    /// The Personas section's selected role, per host — the boss's own
    /// persona id is a valid entry like any role's.
    personas_selected: HashMap<DaemonKey, Uuid>,
    /// The Chains section's selected employee chain, per host.
    chains_selected: HashMap<DaemonKey, Uuid>,
    /// Per-section filters, per host: the Employees view and the Plans and
    /// Deliverables library filters.
    employees_view: HashMap<DaemonKey, BossEmployeesView>,
    plans_filter: HashMap<DaemonKey, BossPlansFilter>,
    deliverables_filter: HashMap<DaemonKey, BossDeliverablesFilter>,
    /// The Personas list's name query — mirrored off the search input so
    /// `sync_boss_page_rows` can filter without an `App` context.
    persona_query: String,
    persona_search: Option<Entity<TextInput>>,
    /// Read-only persona instructions — the detail pane's markdown cache,
    /// selection, and scroll position, keyed to the selected persona.
    persona_markdown: RefCell<Option<(Uuid, MarkdownView)>>,
    persona_selection: TranscriptSelection,
    persona_scroll: ScrollHandle,
    persona_scrollbar: Rc<ScrollbarState>,
    /// Per-persona expansion for the shipped-default card — comparison,
    /// shipped text, and the reset confirmation, keyed by persona id.
    persona_default_pane: HashMap<Uuid, PersonaDefaultPane>,
    persona_delete_confirmation: Option<(DaemonKey, Uuid)>,
    /// The shipped↔saved diff text for an expanded comparison, keyed to
    /// the markdown fingerprint it was computed from.
    persona_diff: RefCell<Option<(Uuid, u64, String)>>,
    /// The unified Memory Records feed per host — records, browse state,
    /// and the pending refresh a visit re-checks for.
    pub(super) memory_feed: HashMap<DaemonKey, MemoryFeed>,
    /// The feed's project choice per host — absent means All projects.
    memory_project: HashMap<DaemonKey, MemoryProjectFilter>,
    /// The `boss_memory_search` field's current text, mirrored on Edited so
    /// row building never touches the input entity.
    pub(super) memory_query: String,
    /// A `Feed` operation parked while another request held the pipe — a
    /// refresh issued mid-flight replaces it rather than dropping. Last
    /// submission wins.
    queued_memory_feed: Option<(DaemonKey, BossOperation)>,
    /// `Retract` operations parked the same way, in click order — unlike a
    /// feed refresh every undo must reach the daemon, so they queue
    /// rather than collapsing.
    queued_memory_retract: VecDeque<(DaemonKey, BossOperation)>,
    /// Every other operation parked while a request held the pipe, in
    /// issue order — a batch archive's members, a second save behind an
    /// in-flight one. Unlike a refresh these are user mutations: every
    /// one must reach the daemon, so they queue rather than dropping.
    queued_ops: VecDeque<(DaemonKey, BossOperation, BossReply)>,
    /// The `(daemon, bucket, note)` identities of retracts issued but not
    /// yet answered — replies pop in submission order since boss requests
    /// serialize through `pending`.
    pending_memory_retracts: VecDeque<(DaemonKey, String, String)>,
    /// Notes confirmed removed this run — a transcript card whose marker
    /// the daemon could not settle still reads removed.
    retracted_memory: HashSet<(DaemonKey, String, String)>,
    editor: Option<BossEditor>,
    generation: u64,
    pub(super) pending: bool,
    pending_reply: Option<BossReply>,
    /// The session that was selected when the in-flight `BossOperation::Open`
    /// went out — the surface the open was asked to navigate away from. Its
    /// reply may activate the chat only while this still holds; a picker
    /// commit or a sidebar click in between retires the intent.
    open_from: Option<Uuid>,
    /// Planning sessions whose `finalizePlan` dispatch went out and did
    /// not come back failed — the approval chip hides and the composer
    /// seals for the in-flight window. Success leaves the entry until
    /// `finalized_at` lands on the session so neither flickers back; a
    /// failed reply removes it so both restore for a retry.
    pub(super) plan_finalizing: HashSet<Uuid>,
    /// An `Open` a boss-chat click carried while another request held the
    /// pipe, parked with the surface it was issued from. The next request
    /// completion re-issues it so the daemon still sees the open — unless
    /// the user has since left that surface, which retires the intent.
    /// Last click wins.
    queued_open: Option<(DaemonKey, BossOperation, Option<Uuid>)>,
    /// A `HistorySearch` parked while another request held the pipe — a
    /// refinement submitted mid-flight replaces the park rather than
    /// dropping silently. Last submission wins.
    queued_history_search: Option<(DaemonKey, BossOperation)>,
    /// The Employees → History lookup state per host — filters, hits,
    /// coverage, and the last error. Absent means never searched.
    history_search: HashMap<DaemonKey, BossHistorySearch>,
    /// The `boss_history_search` field's current text, mirrored on Edited
    /// so row building never touches the input entity.
    pub(super) history_query: String,
    list: ListState,
    scrollbar: Rc<ScrollbarState>,
    rows: Vec<BossItem>,
    avatar_queue: RefCell<VecDeque<(String, AvatarStyle, u32, u8)>>,
    // Marks keys queued or in flight so a render pass cannot enqueue
    // duplicates; exhausted failures stay marked to bound retry churn.
    // Eviction clears the mark — a face on screen may be asked for again.
    avatar_requested: RefCell<HashSet<((String, AvatarStyle), u32)>>,
    avatars: HashMap<(String, AvatarStyle), HashMap<u32, AvatarFaces>>,
    avatar_active: usize,
    focus: Option<FocusHandle>,
}

impl Default for BossUi {
    fn default() -> Self {
        Self {
            states: HashMap::new(),
            chat_reading: BossChatReading::default(),
            transcript_task_count: Cell::new(0),
            chat_workers: HashMap::new(),
            chat_working_since: HashMap::new(),
            deferred_chat_refresh: None,
            chat_viewport: BossChatViewportDelivery::default(),
            reply_drafts: HashMap::new(),
            chat_retries_in_flight: HashSet::new(),
            chat_retry: HashMap::new(),
            counsel_review_expanded: HashMap::new(),
            pin_rows: HashMap::new(),
            pin_scope_labels: HashMap::new(),
            pin_history: HashSet::new(),
            pin_editor: None,
            chat_page_loading: HashSet::new(),
            chat_page_failed: HashSet::new(),
            chat_history: HashMap::new(),
            history_render_session: Cell::new(None),
            outcome_rows: HashMap::new(),
            goals_list: ListState::new(0, ListAlignment::Top, px(640.0)),
            commits: super::boss_commits::BossCommits::default(),
            goals_scrollbar: ScrollbarState::new(),
            goals_list_owner: None,
            goals_signature: None,
            goals_reveal: None,
            goals_project: HashMap::new(),
            goals_query: String::new(),
            task_handoffs: HashMap::new(),
            goals_collapsed: HashSet::new(),
            goals_collapsed_seeded: HashSet::new(),
            goals_history_expanded: HashSet::new(),
            goals_row_expanded: HashSet::new(),
            goals_focus_handles: HashMap::new(),
            projects: HashMap::new(),
            hosts: Vec::new(),
            managed: HashSet::new(),
            request_sessions: HashSet::new(),
            rotated_chat_drafts: HashMap::new(),
            identities: HashMap::new(),
            buckets: HashMap::new(),
            buckets_requested: RefCell::new(HashSet::new()),
            memory_files: HashMap::new(),
            memory_files_requested: RefCell::new(HashSet::new()),
            employee_checks: HashMap::new(),
            job_titles: HashMap::new(),
            employee_icons: HashMap::new(),
            active: HashMap::new(),
            working: HashSet::new(),
            employee_purposes: HashMap::new(),
            expired: HashSet::new(),
            attention: HashSet::new(),
            workspace_transitions: HashSet::new(),
            queued: HashMap::new(),
            dispatching: HashSet::new(),
            queued_model_targets: HashMap::new(),
            start_now_pending: HashSet::new(),
            recent: HashMap::new(),
            sidebar_idle_visible: HashMap::new(),
            sidebar_errand_idle_visible: HashMap::new(),
            sidebar_employee_idle_visible: HashMap::new(),
            command_deliverable: None,
            composer_targets: HashMap::new(),
            employee_composer_interactions: HashMap::new(),
            employee_composer_submissions: HashMap::new(),
            pending_deliverable: None,
            deliverable_page: None,
            deliverable_page_scroll: HashMap::new(),
            revision: 0,
            page: None,
            last_section: HashMap::new(),
            plans_selected: HashMap::new(),
            personas_selected: HashMap::new(),
            chains_selected: HashMap::new(),
            employees_view: HashMap::new(),
            plans_filter: HashMap::new(),
            deliverables_filter: HashMap::new(),
            persona_query: String::new(),
            persona_search: None,
            persona_markdown: RefCell::new(None),
            persona_selection: TranscriptSelection::default(),
            persona_scroll: ScrollHandle::new(),
            persona_scrollbar: ScrollbarState::new(),
            persona_default_pane: HashMap::new(),
            persona_delete_confirmation: None,
            persona_diff: RefCell::new(None),
            memory_feed: HashMap::new(),
            memory_project: HashMap::new(),
            memory_query: String::new(),
            queued_memory_feed: None,
            queued_memory_retract: VecDeque::new(),
            queued_ops: VecDeque::new(),
            pending_memory_retracts: VecDeque::new(),
            retracted_memory: HashSet::new(),
            editor: None,
            generation: 0,
            pending: false,
            pending_reply: None,
            open_from: None,
            plan_finalizing: HashSet::new(),
            queued_open: None,
            queued_history_search: None,
            history_search: HashMap::new(),
            history_query: String::new(),
            list: ListState::new(0, ListAlignment::Top, px(640.0)),
            scrollbar: ScrollbarState::new(),
            rows: Vec::new(),
            avatar_queue: RefCell::new(VecDeque::new()),
            avatar_requested: RefCell::new(HashSet::new()),
            avatars: HashMap::new(),
            avatar_active: 0,
            focus: None,
        }
    }
}

/// One memory bucket the `@` mention pool can name — the fields a
/// `ListBuckets` reply carries, parsed at fetch so rows never read the
/// daemon's loose JSON.
#[derive(Clone)]
pub(super) struct BossBucketRef {
    pub id: String,
    pub name: String,
    pub purpose: String,
}

/// The `ListBuckets` reply's per-bucket shape — the daemon serializes the
/// memory engine's record as loose JSON, so the client reads only the
/// fields a mention needs.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireBossBucket {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    purpose: String,
}

/// A Goals panel section, in display order. Only `EmployeeGoal::Goal`
/// records reach these lists — errands never appear in the tab.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum BossGoalSection {
    Pending,
    Blocked,
    InProgress,
    Finished,
}

/// One daemon-owned outcome prepared for the Tasks panel — the durable
/// record plus the roster members linked to it. The panel lists outcomes
/// only: an assignment without `Assignment::outcome_id` produces no row,
/// and no synthetic outcome is created to give unlinked work a row.
#[derive(Clone)]
pub(super) struct BossOutcomeRow {
    /// The durable record — outcome text, stored state, recorded waits,
    /// handoffs, and the chronological assignment history.
    pub outcome: waku_protocol::boss::BossOutcome,
    /// Members linked by `Assignment::outcome_id` — live roster records
    /// first, then retired ones, each in roster order. Live records drive
    /// the status join; expired and retired ones still classify their
    /// settled attempts.
    pub members: Vec<BossOutcomeMember>,
    /// Attention derived across both rosters, the durable history, and
    /// bound chains — an unresolved failure, a flagged blocker, an open
    /// completion conflict, or a paused chain's unhandled exception,
    /// including a settled attempt whose roster record is gone.
    pub attention: bool,
    /// The newest stamp among the attention evidence — `None` when every
    /// piece predates the stamp fields, which is always older than any
    /// wait stamped since. Lets a recorded wait order itself against the
    /// evidence it acknowledges.
    pub attention_at: Option<u64>,
}

/// An outcome member's roster record plus its queue position. The record
/// rides along so the render pass reads lifecycle, ticket waits, and
/// settle evidence without rescanning the roster.
#[derive(Clone)]
pub(super) struct BossOutcomeMember {
    pub employee: waku_protocol::boss::BossEmployee,
    /// 1-based admission order among the daemon's queued employees —
    /// `None` once dispatched or for members that never queued.
    pub queue_rank: Option<usize>,
}

/// The employee card's prepared face — the Gaze eye layers when that
/// style animates, else the still raster or the placeholder's initial.
/// Rasters resolve while the caller holds the view so a virtualized
/// list's item builder can paint without re-leasing it.
#[derive(Clone)]
pub(super) enum BossEmployeeAvatar {
    Gaze {
        faces: Arc<GazeFaces>,
        shift: (f32, f32),
    },
    Still {
        image: Option<Arc<gpui::RenderImage>>,
        circular: bool,
        initial: SharedString,
    },
}

/// A required-plan chip's resolved state — the bound plan's open target
/// and whether the blocked retry shows. Resolved beside the row so the
/// shared card builds the chips from a weak handle.
#[derive(Clone, Copy)]
pub(super) struct BossEmployeePlanRecovery {
    /// The bound plan's session while it still resolves — the Open chip's
    /// target.
    pub open: Option<Uuid>,
    /// The required plan's review is blocked — the Retry chip shows.
    pub retry: bool,
}

/// One employee row's prepared paint data — the Employees tab paints it
/// through `boss_employee_row_element` while an expanded outcome's member
/// list paints the sidebar-styled `boss_goal_employee_element` in the
/// right panel, so both surfaces resolve the same record the same way.
pub(super) struct BossEmployeeRow {
    /// Element-id slot — "page" on the Employees tab, the outcome's
    /// `outcome:session:generation` entry key inside an expanded row —
    /// keeps the id unique when one employee shows on both surfaces.
    pub slot: String,
    /// The row's activation destination.
    pub session_id: Uuid,
    pub avatar: BossEmployeeAvatar,
    pub name: String,
    /// Employee rows keep the job title here; outcome rows lead with it
    /// and append their attempt and finisher context.
    pub detail: String,
    pub job_icon: &'static str,
    pub project: Option<String>,
    /// The right-aligned relative stamp, resolved against `now`.
    pub stamp: Option<u64>,
    pub now: u64,
    pub status: Option<(String, Hsla)>,
    /// The sidebar-style status marker — icon path and whether it spins,
    /// colored by `status`.
    pub status_marker: Option<(&'static str, bool)>,
    /// Boss-flagged attention — the sidebar row's unread dot beside the
    /// status marker.
    pub attention: bool,
    /// Virtualized rows keep a persistent focus handle so a remount
    /// across sections holds focus; the page list's tab stop is `None`.
    pub focus: Option<FocusHandle>,
    /// Rows without a resolvable session stay inert — no pointer, tab
    /// stop, or activation.
    pub navigable: bool,
    /// Nested under an outcome row — indented past its marker column.
    pub nested: bool,
    pub aria: Option<String>,
}

/// An outcome's attention flag and the newest stamp among its evidence —
/// the roster's unresolved members, an open completion conflict, settled
/// history rows whose roster record is gone so a failure cannot lose
/// attention when the employee retires, and a paused chain's unhandled
/// exception — stalled work the owner still owes an answer, matching the
/// reminder scan's reading. Pending handoffs are owed decisions, not
/// attention: the row surfaces them through its own follow-up state.
/// `attention_at` stays `None` when every piece of evidence predates the
/// stamp fields — such records are always older than any wait stamped
/// since. Shared with the boss digest through
/// [`waku_protocol::boss::BossOutcome::attention_evidence`].
fn boss_outcome_attention(
    outcome: &waku_protocol::boss::BossOutcome,
    members: &[BossOutcomeMember],
    chains: &[waku_protocol::chains::EmployeeChain],
) -> (bool, Option<u64>) {
    outcome.attention_evidence(members.iter().map(|member| &member.employee), chains)
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum BossItem {
    InstructionPin {
        id: Uuid,
        revision: u64,
    },
    Employee(Uuid),
    Persona(Uuid),
    /// A `BossState.planning` record's session — Plans tab rows.
    Plan(Uuid),
    /// A `BossState.deliverables` record — the library rows.
    Deliverable(Uuid),
    /// A `BossState.chains` record — the Chains tab rows.
    Chain(Uuid),
    /// A History lookup hit — the index into the host's accumulated
    /// `BossHistorySearch::hits`.
    HistoryHit(usize),
    /// The History lookup's coverage row — scope, caveats, and the
    /// continuation affordance, drawn after the hits.
    HistoryFooter,
    /// A unified Memory Records row — the index into the host feed's
    /// `records`, stable across search and project filtering.
    MemoryRecord(usize),
    /// The feed's "show more" affordance, drawn after the revealed records
    /// with the filtered count still hidden behind it.
    MemoryFooter {
        remaining: usize,
    },
}

/// The persona form behind the detail pane's deliberate Edit mode —
/// `persona` is `Uuid::nil()` while a new role is being drafted.
struct BossEditor {
    key: DaemonKey,
    persona: Uuid,
    name: Entity<TextInput>,
    content: Entity<TextInput>,
    pinned: Entity<TextInput>,
    buckets: Entity<TextInput>,
    permissions: PersonaPermissions,
    icon: Option<CustomCommandIcon>,
    original_icon: Option<CustomCommandIcon>,
    default_purpose: Option<waku_protocol::boss::EmployeePurpose>,
    original_default_purpose: Option<waku_protocol::boss::EmployeePurpose>,
    original: Vec<String>,
    original_permissions: PersonaPermissions,
    integrations: Vec<String>,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum BossReply {
    Instructions,
    InstructionsSaved,
    Open,
    List,
    /// The unified `Feed` page for the Memory section's record list.
    MemoryFeed,
    /// A transcript memory card's Undo — the retracted note's identity
    /// rides `pending_memory_retracts` since this enum stays `Copy`.
    MemoryRetract,
    Saved,
    /// A `finalizePlan` dispatch for the planning session it names — the
    /// id marks the press's in-flight window so the chip hides and the
    /// composer seals until the reply lands.
    Finalize(Uuid),
    /// A shipped-default action — reset, undo, keep, or a proposal
    /// decision. The result refreshes state like `Saved` without the
    /// editor bookkeeping.
    PersonaDefault,
    /// The human's pick of the canonical Employee base — reports its own
    /// toast rather than the instruction-update one.
    BaseChoice,
    /// A manual `resume` dispatch — confirms the re-admission and pulls
    /// the fresh roster rather than reusing `Saved`'s editor bookkeeping.
    Resume,
    /// The paused-refresh banner's retry — confirms the dispatch and
    /// refreshes state like `Resume`.
    RotationRetry,
    /// A `/clear` dispatch — its Session reply takes the same landing the
    /// boss row's Open gets: swap bookkeeping, catalog insert, activation.
    Clear,
    CounselOpen(Option<Uuid>),
    CounselDecision,
    /// An Employees → History lookup — the reply merges into the host's
    /// `BossHistorySearch` instead of the roster list.
    HistorySearch,
}

/// Expansion state for one canonical default's instructions card.
#[derive(Clone, Copy, Default)]
struct PersonaDefaultPane {
    /// The saved↔shipped unified diff is on screen.
    compare: bool,
    /// The full latest shipped instructions are on screen.
    shipped: bool,
    /// The reset confirmation preview is on screen.
    reset_preview: bool,
}

/// Active employees keep newest-summon-first order. Finished employees sort
/// by their most recent ended turn, falling back to their summon stamp for
/// sessions without a completion timestamp.
fn sort_boss_employees(
    employees: &mut Vec<&waku_protocol::boss::BossEmployee>,
    sessions: &HashMap<Uuid, &waku_protocol::model::AgentSession>,
) {
    employees.sort_by_key(|employee| {
        let session = sessions.get(&employee.session_id).copied();
        let timestamp = if employee.expired() {
            session
                .and_then(|session| {
                    session
                        .turns
                        .iter()
                        .filter_map(|turn| turn.completed_at)
                        .max()
                })
                .or_else(|| session.and_then(|session| session.last_reply_at))
                .or(employee.created_at)
                .or_else(|| session.map(|session| session.created_at))
                .unwrap_or(0)
        } else {
            employee
                .created_at
                .or_else(|| session.map(|session| session.created_at))
                .unwrap_or(0)
        };
        (
            employee.expired(),
            std::cmp::Reverse(timestamp),
            employee.session_id,
        )
    });
}

/// The icon an employee's rows show: the summon-set icon first, then its
/// persona's — restricted to the employee icon set either way.
fn employee_icon(
    employee: &waku_protocol::boss::BossEmployee,
    state: &BossState,
) -> Option<CustomCommandIcon> {
    employee
        .icon
        .filter(|icon| icon.is_employee_icon())
        .or_else(|| {
            state
                .personas
                .iter()
                .find(|persona| persona.id == employee.persona_id)
                .and_then(|persona| persona.icon)
                .filter(|icon| icon.is_employee_icon())
        })
}

/// `Waku::session_is_employee` without the self: an employee is managed by
/// a boss — stamped `boss_managed` at summon or still in the live `managed`
/// roster — while the boss's own surfaces (`boss_chat`, planning sessions)
/// are not employees.
fn employee_session(
    session: &AgentSession,
    managed: &HashSet<Uuid>,
    boss_chat: bool,
    experiment_enabled: bool,
) -> bool {
    experiment_enabled
        && (session.boss_managed || managed.contains(&session.id))
        && !boss_chat
        && !session.is_planning()
}

/// An archived employee session, read off durable state: `archived_at`
/// from the archive and `boss_managed` from the summon both survive the
/// employee's roster retirement, which is how history and search still
/// reach the task after the row is gone.
fn archived_employee_session(
    session: &AgentSession,
    managed: &HashSet<Uuid>,
    boss_chat: bool,
    experiment_enabled: bool,
) -> bool {
    session.archived_at.is_some()
        && employee_session(session, managed, boss_chat, experiment_enabled)
}

// Only turns still awaiting settlement on this timeline contribute to the
// shared indicator. Clear retains request history for replay and deduplication.
fn chat_working_since(state: &BossState) -> Option<u64> {
    use waku_protocol::boss_chat::RequestStatus;

    let pending: HashSet<_> = state.chat_requests.iter()
        .filter(|request| matches!(request.status, RequestStatus::Active | RequestStatus::Blocked))
        .flat_map(|request| request.coordinator_turns.iter().filter_map(|(id, result)| {
            (result.is_none() && !request.unconfirmed_turns.contains(id)).then_some(*id)
        }))
        .collect();
    if pending.is_empty() {
        return None;
    }
    let visible: HashSet<_> = state.chat_appearances.iter()
        .filter(|row| !row.repeated_context && pending.contains(&row.event_id))
        .map(|row| row.event_id)
        .collect();
    state.chat_prompts.iter()
        .filter(|prompt| visible.contains(&prompt.id))
        .map(|prompt| prompt.submitted_at / 1000)
        .min()
}

fn is_boss_chat_surface(
    state: &BossState,
    session_id: Uuid,
    project_identity: Option<Uuid>,
) -> bool {
    state.counsel.session_id != Some(session_id)
        && !state.chat_requests.iter().any(|request| request.coordinator_session == Some(session_id))
        && (state.session_id == Some(session_id) || project_identity == Some(state.identity.id))
}

/// The Boss state owning one of the boss's own surfaces — its chat's
/// `session_id` or a `planning` record's. Employee sessions resolve
/// through `boss_ui.identities` instead, so this answers only for the
/// boss itself.
fn boss_state_owning_session(
    states: &HashMap<DaemonKey, BossState>,
    session_id: Uuid,
) -> Option<&BossState> {
    states.values().find(|state| {
        state.session_id == Some(session_id)
            || state
                .planning
                .iter()
                .any(|plan| plan.session_id == session_id)
    })
}

/// The boss document's `session_id` trails the task catalog across a
/// rotation: the retired chat is archived and its replacement pushed with
/// the task state while the document only lands on the next boss load — and
/// a submission parked on the retired chat keeps its id outright. Resolve a
/// recorded boss chat to the live one while the client can tell them apart:
/// the session itself while it still takes prompts, the swap the client
/// already recorded, or the unarchived boss-managed chat that shares the
/// retired chat's project — exactly one can be live, and planning sessions
/// are a different kind. Anything else passes through.
fn live_boss_chat_session(
    sessions: &[AgentSession],
    identities: &HashSet<Uuid>,
    rotated: &HashMap<Uuid, Uuid>,
    recorded: Uuid,
) -> Uuid {
    // A state refresh can land while the catalog still trails; follow
    // recorded swaps to their end so chained rotations resolve too.
    let mut resolved = recorded;
    for _ in 0..8 {
        match rotated.get(&resolved) {
            Some(&next) if next != resolved => resolved = next,
            _ => break,
        }
    }
    let Some(entry) = sessions.iter().find(|session| session.id == resolved) else {
        return resolved;
    };
    if entry.archived_at.is_none()
        || !entry.boss_managed
        || entry.planning.is_some()
        || !identities.contains(&entry.project_id)
    {
        return resolved;
    }
    let mut replacements = sessions.iter().filter(|session| {
        session.id != resolved
            && session.boss_managed
            && session.planning.is_none()
            && session.project_id == entry.project_id
            && session.archived_at.is_none()
    });
    match (replacements.next(), replacements.next()) {
        (Some(session), None) => session.id,
        _ => resolved,
    }
}

/// The session an activation or selection should land on: a retired Boss
/// chat's id resolves to its live replacement when the catalog already
/// carries it — the rotation's session swap is not a navigation boundary.
/// Anything else — a live chat, an unrelated session, a replacement the
/// push has not delivered yet — answers the requested id.
fn boss_chat_activation_target(
    sessions: &[AgentSession],
    identities: &HashSet<Uuid>,
    rotated: &HashMap<Uuid, Uuid>,
    requested: Uuid,
) -> Uuid {
    let resolved = live_boss_chat_session(sessions, identities, rotated, requested);
    if resolved != requested && sessions.iter().any(|session| session.id == resolved) {
        resolved
    } else {
        requested
    }
}

/// Whether a recorded history hop to `id` can never move the view: the
/// session left the catalog without a `remove`, or the id — possibly
/// through a Boss rotation, whose swap is not a navigation boundary —
/// already resolves to the task on screen. Taking the hop either wedges
/// on the missing row or lands where the user is, so the entry only
/// swallows a press while the button still reports history beneath it.
pub(super) fn dead_navigation_task_entry(
    sessions: &[AgentSession],
    identities: &HashSet<Uuid>,
    rotated: &HashMap<Uuid, Uuid>,
    id: Uuid,
    current: Option<Uuid>,
) -> bool {
    !sessions.iter().any(|session| session.id == id)
        || Some(boss_chat_activation_target(
            sessions, identities, rotated, id,
        )) == current
}

/// Whether the session is a Boss chat a rotation retired — an archived,
/// boss-managed, non-planning session inside a boss identity's workspace.
/// The document's pointer may still name it while the swap's pushes are in
/// flight, so it is never a surface to activate or restore.
fn is_retired_boss_chat(session: &AgentSession, identities: &HashSet<Uuid>) -> bool {
    session.archived_at.is_some()
        && session.boss_managed
        && session.planning.is_none()
        && identities.contains(&session.project_id)
}

/// The chat an `Open` can activate from the catalog. An unresolved pointer
/// still needs the daemon to create or recover the chat.
fn cataloged_boss_open_session<'a>(
    sessions: &'a [AgentSession],
    identities: &HashSet<Uuid>,
    rotated: &HashMap<Uuid, Uuid>,
    recorded: Option<Uuid>,
) -> Option<&'a AgentSession> {
    let resolved = live_boss_chat_session(sessions, identities, rotated, recorded?);
    sessions
        .iter()
        .find(|session| session.id == resolved)
        .filter(|session| !is_retired_boss_chat(session, identities))
}

/// Whether a parked boss `Open` still re-issues once the pipe frees — only
/// while the selection sits where the click left it. A selection that moved
/// to the recorded chat's live replacement is the rotation repointing
/// underneath the click, not the user leaving the surface.
fn queued_boss_open_still_applies(
    sessions: &[AgentSession],
    identities: &HashSet<Uuid>,
    rotated: &HashMap<Uuid, Uuid>,
    from: Option<Uuid>,
    selected: Option<Uuid>,
) -> bool {
    selected == from
        || from.zip(selected).is_some_and(|(from, selected)| {
            live_boss_chat_session(sessions, identities, rotated, from) == selected
        })
}

fn viewed_plan_just_finalized(
    previous: Option<&BossState>,
    current: &BossState,
    selected_session: Option<Uuid>,
) -> bool {
    let Some(previous) = previous.filter(|previous| previous.identity.id == current.identity.id)
    else {
        return false;
    };
    let Some(session_id) = selected_session else {
        return false;
    };
    previous
        .planning
        .iter()
        .any(|plan| plan.session_id == session_id && plan.finalized_at.is_none())
        && current
            .planning
            .iter()
            .any(|plan| plan.session_id == session_id && plan.finalized_at.is_some())
}

impl Waku {
    // Only pre-stream rows can require a separate session detail refresh.
    pub(super) fn refresh_boss_chat_transcript(&mut self, cx: &mut Context<Self>) {
        self.boss_ui.deferred_chat_refresh = None;
        self.index_boss_chat_rows();
        let Some(key) = self.boss_chat_key() else { return };
        let Some(state) = self.boss_ui.states.get(&key) else { return };
        let Some(chat) = self.selected_session().filter(|chat| state.session_id == Some(chat.id)) else {
            return;
        };
        let id = chat.id;
        // A newer publish can overtake an earlier page or detail read.
        // Coalesce those notifications and check again after the read lands.
        let window = self.transcript_views.get(&id);
        if self.session_hydrations.contains(id) || window.is_some_and(|view| view.loading_after) {
            self.boss_ui.deferred_chat_refresh = Some(id);
            return;
        }
        if !chat.detail_loaded || window.is_some_and(|view| view.has_more_after) {
            return;
        }
        let visible: HashSet<_> = state.chat_appearances.iter()
            .filter(|row| !row.repeated_context)
            .map(|row| row.event_id)
            .collect();
        let prompt = state.chat_prompts.iter().rev().find(|p| visible.contains(&p.id) && !state.chat_timeline.messages.contains_key(&p.id));
        // Coordinator responses are rendered directly from BossState.
        let coordinators: HashSet<_> = state.chat_requests.iter()
            .filter_map(|request| request.coordinator_session)
            .collect();
        let event = state.chat_events.iter().rev().find(|event| {
            visible.contains(&event.id)
                && !state.chat_timeline.events.contains(&event.id)
                && !event.task_id.is_some_and(|task| coordinators.contains(&task))
                && !matches!(event.content, waku_protocol::boss_chat::EventContent::Deliverable { .. })
        });
        // A cold window can exclude older unread messages. Leave those to
        // the backward paging path that restores the reader's position.
        let page_start = window
            .filter(|view| view.has_more_before)
            .and_then(|_| chat.messages.first())
            .map_or(0, |message| message.created_at);
        let targets = [
            prompt.map(|prompt| (prompt.id, prompt.submitted_at)),
            event.map(|event| (event.id, event.created_at)),
        ];
        let missing = targets.into_iter().flatten().any(|(target, at)| {
            at / 1000 >= page_start
                && !chat.messages.iter().rev().any(|message| message.id == target)
                && !self.pending_transcript_prompts(id).any(|preview| preview.id == target)
        });
        if !missing {
            return;
        }
        if window.is_some_and(|view| view.seq_hi > 0) {
            self.extend_window_after_provider_refresh(id, cx);
        } else {
            self.stale_task_details.insert(id);
            self.ensure_session_loaded(id, cx);
        }
    }

    pub(super) fn drain_boss_events(&mut self, cx: &mut Context<Self>) -> bool {
        self.apply_boss_events(false, cx)
    }

    fn apply_boss_events(&mut self, mut changed: bool, cx: &mut Context<Self>) -> bool {
        let mut finalized_plan_host = None;
        while let Ok((key, mut state)) = self.boss_events.try_recv() {
            // A reply already in flight can arrive after the host is removed.
            if let DaemonKey::Remote(host) = key
                && !self.state.remote_hosts.iter().any(|record| record.id == host)
            {
                continue;
            }
            if self.boss_ui.states.get(&key).is_some_and(|previous| {
                previous.identity.id == state.identity.id && (previous.revision > state.revision
                    || (previous.revision == state.revision && previous.chat_appearances.len() > state.chat_appearances.len()))
            }) {
                continue;
            }
            // A decision reply can beat an older full-state push. Preserve
            // its Counsel revision until the matching snapshot arrives.
            if let Some(previous) = self.boss_ui.states.get(&key).filter(|previous| {
                previous.identity.id == state.identity.id
                    && previous.counsel.revision > state.counsel.revision
            }) {
                state.counsel = previous.counsel.clone();
            }
            // Agent-initiated approval has no BossReply in this client.
            // Follow its live state transition, but don't redirect when
            // opening an already-finalized plan or syncing another host.
            if viewed_plan_just_finalized(
                self.boss_ui.states.get(&key),
                &state,
                self.state.selected_session,
            ) && !self
                .state
                .selected_session
                .is_some_and(|id| self.boss_ui.plan_finalizing.contains(&id))
            {
                finalized_plan_host = Some(key);
            }
            // Rotation re-keys the boss's chat whether or not the swap
            // redirects this client — a voice pad parked on the retired
            // session moves to its replacement either way.
            let rotated_session = self
                .boss_ui
                .states
                .get(&key)
                .filter(|previous| previous.identity.id == state.identity.id)
                .and_then(|previous| previous.session_id)
                .zip(state.session_id)
                .filter(|(old, new)| old != new);
            let queue_rank = boss_queue_ranks(&state);
            let rows = Arc::new(
                state
                    .outcomes
                    .iter()
                    .map(|outcome| {
                        let members: Vec<BossOutcomeMember> = state
                            .employees
                            .iter()
                            .chain(state.retired_employees.iter())
                            .filter(|employee| {
                                employee
                                    .assignment
                                    .as_ref()
                                    .is_some_and(|assignment| assignment.outcome_id == outcome.id)
                            })
                            .map(|employee| BossOutcomeMember {
                                queue_rank: queue_rank.get(&employee.session_id).copied(),
                                employee: employee.clone(),
                            })
                            .collect();
                        let (attention, attention_at) =
                            boss_outcome_attention(outcome, &members, &state.chains);
                        BossOutcomeRow {
                            attention,
                            attention_at,
                            outcome: outcome.clone(),
                            members,
                        }
                    })
                    .collect(),
            );
            self.boss_ui.outcome_rows.insert(key, rows);
            // A plan document write bumps the Boss revision — re-arm every
            // planning session's read so a waiting strip mounts its plan tab
            // once the file holds real contents.
            let planning = state.planning.clone();
            self.boss_ui.pin_rows.retain(|(host, _), _| *host != key);
            self.boss_ui
                .pin_scope_labels
                .retain(|(host, _), _| *host != key);
            for pin in &state.instruction_pins {
                self.boss_ui.pin_rows.insert((key, pin.id), pin.clone());
                if let Some(project_id) = pin.project_id {
                    let label = self
                        .state
                        .projects
                        .iter()
                        .find(|project| project.id == project_id)
                        .map(|project| project.name.clone())
                        .unwrap_or_else(|| tr!("boss.instruction_unknown_project"));
                    self.boss_ui.pin_scope_labels.insert((key, pin.id), label);
                }
            }
            // A page reset on reconnect can omit the target of an open draft.
            let partial = state.chat_timeline.has_older && self.boss_ui.states.get(&key)
                .is_some_and(|old| old.identity.id == state.identity.id
                    && old.chat_timeline.generation == state.chat_timeline.generation);
            if !partial && self.boss_ui.reply_drafts.get(&key).is_some_and(|(target, _)| {
                !state.chat_appearances.iter().any(|row| {
                    row.id == target.appearance_id && row.event_id == target.event_id
                })
            }) {
                self.boss_ui.reply_drafts.remove(&key);
            }
            self.sidebar_intents.observe_boss(key, &mut state);
            self.boss_ui.chat_working_since.remove(&key);
            if let Some(started) = chat_working_since(&state) {
                self.boss_ui.chat_working_since.insert(key, started);
            }
            let coordinators: HashSet<_> = state.chat_requests.iter()
                .filter_map(|request| request.coordinator_session)
                .collect();
            self.boss_ui.chat_workers.insert(key, state.employees.iter()
                .filter(|employee| {
                    employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Working
                        && employee.blocker.is_none()
                        && !coordinators.contains(&employee.session_id)
                })
                .map(|employee| employee.session_id)
                .collect());
            self.boss_ui.states.insert(key, state);
            if let Some((from, to)) = rotated_session {
                self.migrate_boss_annotations(key, from, to, cx);
                self.migrate_voice_scratchpad(from, to);
                self.migrate_boss_composer_draft(from, to, cx);
                self.migrate_boss_queue_drain(from, to);
            }
            for plan in planning {
                self.ensure_plan_doc(key, plan.session_id, &plan.plan_file, true, cx);
            }
            changed = true;
        }
        if changed {
            self.boss_ui.hosts = self.boss_ui.states.keys().copied().collect();
            self.boss_ui.hosts.sort_by_key(|key| match key {
                DaemonKey::Local => String::new(),
                DaemonKey::Remote(id) => id.to_string(),
            });
            self.boss_ui.request_sessions = self.boss_ui.states.values()
                .flat_map(|state| state.chat_requests.iter().filter_map(|request| request.coordinator_session))
                .collect();
            self.boss_ui.managed.clone_from(&self.boss_ui.request_sessions);
            self.boss_ui.identities.clear();
            self.boss_ui.employee_checks.clear();
            self.boss_ui.job_titles.clear();
            self.boss_ui.employee_icons.clear();
            self.boss_ui.working.clear();
            self.boss_ui.employee_purposes.clear();
            self.boss_ui.expired.clear();
            self.boss_ui.attention.clear();
            self.boss_ui.workspace_transitions.clear();
            self.boss_ui.queued.clear();
            self.boss_ui.dispatching.clear();
            self.boss_ui.queued_model_targets.clear();
            let sessions_by_id: HashMap<Uuid, &waku_protocol::model::AgentSession> = self
                .state
                .sessions
                .iter()
                .map(|session| (session.id, session))
                .collect();
            for (key, state) in &self.boss_ui.states {
                if let Some(id) = state.session_id {
                    self.boss_ui.managed.insert(id);
                }
                for employee in state.employees.iter().chain(state.retired_employees.iter()) {
                    if let Some(ticket) = &employee.ticket
                        && (ticket.require_verification || !ticket.checks.is_empty())
                    {
                        self.boss_ui
                            .employee_checks
                            .insert(employee.session_id, employee_check_text(ticket));
                    }
                }
                let queue_rank = boss_queue_ranks(state);
                let mut employees = state.employees.iter().collect::<Vec<_>>();
                sort_boss_employees(&mut employees, &sessions_by_id);
                self.boss_ui.recent.insert(
                    *key,
                    employees.iter().map(|entry| entry.session_id).collect(),
                );
                self.boss_ui.active.insert(
                    *key,
                    employees
                        .iter()
                        .filter(|entry| !entry.expired())
                        .map(|entry| entry.session_id)
                        .collect(),
                );
                for employee in employees {
                    if let Some(purpose) = employee.purpose {
                        self.boss_ui
                            .employee_purposes
                            .insert(employee.session_id, purpose);
                    }
                    self.boss_ui
                        .job_titles
                        .insert(employee.session_id, employee.job_title.clone());
                    self.boss_ui
                        .employee_icons
                        .insert(employee.session_id, employee_icon(employee, state));
                    self.boss_ui.managed.insert(employee.session_id);
                    if employee.workspace_transition {
                        self.boss_ui
                            .workspace_transitions
                            .insert(employee.session_id);
                    }
                    if employee.expired() {
                        self.boss_ui.expired.insert(employee.session_id);
                    } else {
                        self.boss_ui.working.insert(employee.session_id);
                    }
                    if employee_attention_is_unread(employee) {
                        self.boss_ui.attention.insert(employee.session_id);
                    }
                    if let Some(detail) =
                        boss_queue_detail(employee, queue_rank.get(&employee.session_id).copied())
                    {
                        self.boss_ui.queued.insert(employee.session_id, detail);
                    } else if employee.lifecycle()
                        == waku_protocol::boss::EmployeeLifecycle::Dispatching
                    {
                        self.boss_ui.dispatching.insert(employee.session_id);
                    }
                    if matches!(
                        employee.lifecycle(),
                        waku_protocol::boss::EmployeeLifecycle::Queued
                            | waku_protocol::boss::EmployeeLifecycle::Dispatching
                    ) && let Some(ticket) = &employee.ticket
                    {
                        self.boss_ui.queued_model_targets.insert(
                            employee.session_id,
                            (
                                *key,
                                ticket.provider,
                                ticket.model.clone(),
                                ticket.reasoning_effort.clone(),
                            ),
                        );
                    }
                    self.boss_ui
                        .identities
                        .insert(employee.session_id, employee.identity.clone());
                }
                // Retired employees leave the visible roster but keep
                // their document record — transcript cards and mention
                // chips are historical content that still resolves them.
                // They stay boss-managed and read as finished, never
                // queued or working; the roster owns any overlap.
                for employee in state.retired_employees.iter() {
                    self.boss_ui
                        .job_titles
                        .entry(employee.session_id)
                        .or_insert_with(|| employee.job_title.clone());
                    self.boss_ui
                        .employee_icons
                        .entry(employee.session_id)
                        .or_insert_with(|| employee_icon(employee, state));
                    self.boss_ui.managed.insert(employee.session_id);
                    self.boss_ui.expired.insert(employee.session_id);
                    self.boss_ui
                        .identities
                        .entry(employee.session_id)
                        .or_insert_with(|| employee.identity.clone());
                }
            }
            // Avatar waits and reveals key on roster membership — a row's
            // hold only makes sense while the employee is still a sidebar
            // candidate, and a re-admitted employee re-waits for its face.
            let roster: HashSet<Uuid> = self.boss_ui.recent.values().flatten().copied().collect();
            self.sidebar_employee_avatar_waits
                .borrow_mut()
                .retain(|id, _| roster.contains(id));
            self.sidebar_employee_avatar_released
                .borrow_mut()
                .retain(|id| roster.contains(id));
            // A ticket now carrying the force flag — or no longer queued at
            // all — has caught up with the press; the card reads the ticket.
            self.boss_ui.start_now_pending.retain(|id| {
                self.boss_ui
                    .states
                    .values()
                    .flat_map(|state| state.employees.iter())
                    .any(|employee| {
                        employee.session_id == *id
                            && employee.lifecycle()
                                == waku_protocol::boss::EmployeeLifecycle::Queued
                            && !employee
                                .ticket
                                .as_ref()
                                .is_some_and(|ticket| ticket.force_start)
                    })
            });
            self.boss_ui.revision = self.boss_ui.revision.wrapping_add(1);
            self.sync_boss_page_rows();
            // A boss chat opening or an employee expiring can arm or
            // disarm the composer's command target.
            self.sync_composer_placeholder(cx);
            // Catalog snapshots omit the Boss pseudo-project. Recover it
            // for a restored chat without activating or uncovering a page.
            // A refresh itself uses only catalog hydration below.
            if let Some(key) = self.boss_chat_key()
                && self
                    .boss_ui
                    .states
                    .get(&key)
                    .is_some_and(|state| !self.boss_ui.projects.contains_key(&state.identity.id))
            {
                let session = self.selected_session();
                let operation = BossOperation::Open {
                    provider: session.map_or(ProviderKind::Codex, |session| session.provider),
                    model: session.and_then(|session| session.model.clone()),
                    mode: session
                        .map(|session| session.runtime_mode)
                        .unwrap_or(self.state.last_runtime_mode),
                };
                self.boss_request(key, operation, BossReply::List, cx);
            }
        }
        if let Some(key) = finalized_plan_host
            && let Some(session_id) = self
                .boss_ui
                .states
                .get(&key)
                .and_then(|state| state.session_id)
        {
            // Finalizing a plan returns to the boss chat at its latest
            // message, regardless of the reader's normal scroll preference.
            self.transcript_scroll_positions.remove(&session_id);
        }
        if let Some(key) = finalized_plan_host {
            self.chat_with_boss(key, cx);
        }
        self.reconcile_boss_chat_refresh(cx);
        self.pump_boss_avatars(cx);
        if changed || self.boss_ui.deferred_chat_refresh.is_some_and(|id| {
            !self.session_hydrations.contains(id)
                && !self.transcript_views.get(&id).is_some_and(|view| view.loading_after)
        }) {
            self.refresh_boss_chat_transcript(cx);
        }
        if changed {
            self.sync_boss_tasks_panel(cx);
        }
        changed
    }

    pub(super) fn remove_remote_boss(&mut self, host: Uuid, cx: &mut Context<Self>) {
        let key = DaemonKey::Remote(host);
        if self.boss_ui.states.remove(&key).is_some() {
            self.boss_ui.active.remove(&key);
            self.boss_ui.recent.remove(&key);
            self.boss_ui.outcome_rows.remove(&key);
            self.boss_ui.pin_rows.retain(|(owner, _), _| *owner != key);
            self.boss_ui
                .pin_scope_labels
                .retain(|(owner, _), _| *owner != key);
            self.apply_boss_events(true, cx);
        }
    }

    /// Re-pull every connected host's Boss document. Boss state has no
    /// broadcast — clients only load it on connect and after task-state
    /// revisions — so flipping the experiment on would otherwise leave the
    /// sidebar rows empty until one of those paths next ran.
    pub(super) fn refresh_boss_states(&mut self, cx: &mut Context<Self>) {
        for (key, _) in self.daemons.connected() {
            self.refresh_boss_state_on(key, cx);
        }
    }

    /// One `ListBuckets` pull for `key` — armed lazily when a boss
    /// surface's `@` pool draws, so a daemon without a memory engine costs
    /// one request rather than a per-keystroke miss. A failure clears the
    /// request flag so the next popup open retries.
    pub(super) fn ensure_boss_buckets(&self, key: DaemonKey, cx: &mut Context<Self>) {
        if self.boss_ui.buckets.contains_key(&key)
            || !self.boss_ui.buckets_requested.borrow_mut().insert(key)
        {
            return;
        }
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            self.boss_ui.buckets_requested.borrow_mut().remove(&key);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss {
                            operation: BossOperation::Memory {
                                operation: MemoryOperation::ListBuckets,
                            },
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.boss_ui.buckets_requested.borrow_mut().remove(&key);
                if let Ok(waku_client::ResponsePayload::Boss {
                    result: BossResult::Memory { buckets: raw, .. },
                }) = result
                {
                    let buckets = raw
                        .iter()
                        .filter_map(|value| {
                            serde_json::from_value::<WireBossBucket>(value.clone()).ok()
                        })
                        .map(|bucket| BossBucketRef {
                            id: bucket.id,
                            name: bucket.name,
                            purpose: bucket.purpose,
                        })
                        .collect();
                    this.boss_ui.buckets.insert(key, Rc::new(buckets));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// One `memory/` tree pull for `key` — the mention pool's memory-file
    /// source, armed the same way [`Self::ensure_boss_buckets`] is: lazily
    /// on first pool draw, one breadth-first `ListFiles` walk per daemon,
    /// retried on the next draw after a failure.
    pub(super) fn ensure_boss_memory_files(&self, key: DaemonKey, cx: &mut Context<Self>) {
        if self.boss_ui.memory_files.contains_key(&key)
            || !self.boss_ui.memory_files_requested.borrow_mut().insert(key)
        {
            return;
        }
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            self.boss_ui
                .memory_files_requested
                .borrow_mut()
                .remove(&key);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut directories = VecDeque::from(["memory".to_owned()]);
                    let mut files = Vec::new();
                    while let Some(path) = directories.pop_front() {
                        let response = client
                            .request(
                                Uuid::nil(),
                                Uuid::nil(),
                                waku_client::Command::Boss {
                                    operation: BossOperation::ListFiles { path: path.clone() },
                                },
                            )
                            .map_err(|error| anyhow::anyhow!("{path}: {error}"))?;
                        let waku_client::ResponsePayload::Boss {
                            result: BossResult::Files { files: listing },
                        } = response
                        else {
                            anyhow::bail!("unexpected memory directory response");
                        };
                        directories.extend(
                            listing
                                .iter()
                                .filter(|file| file.directory)
                                .map(|file| file.path.clone()),
                        );
                        files.extend(listing);
                    }
                    Ok::<_, anyhow::Error>(files)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.boss_ui
                    .memory_files_requested
                    .borrow_mut()
                    .remove(&key);
                if let Ok(files) = result {
                    this.boss_ui.memory_files.insert(key, Rc::new(files));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetch one host's Boss document off the UI thread. The daemon still
    /// answers for its own copy of the experiment setting, and a returned
    /// state lands through `drain_boss_events` like any other boss reply.
    pub(super) fn refresh_boss_state_on(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        let Some(supervisor) = self.daemons.supervisor(key) else {
            return;
        };
        let client = supervisor.client();
        let boss_updates = self.boss_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(state) = super::runtime::load_remote_boss_state(&client) {
                    let _ = boss_updates.send((key, state));
                    signal_event_pump(&event_wake);
                }
            })
            .detach();
    }

    /// The list rows one section shows under its current filter — computed
    /// from live state so every render and revision sees the same order.
    /// Personnel rows follow `recent`'s newest-summon-first order; plans and
    /// deliverables sort newest first inside each filter.
    fn boss_page_rows(&self, key: DaemonKey, tab: BossTab) -> Vec<BossItem> {
        if tab == BossTab::Memory {
            let Some(feed) = self.boss_ui.memory_feed.get(&key) else {
                return Vec::new();
            };
            if !feed.loaded {
                return Vec::new();
            }
            let query = self.boss_ui.memory_query.trim().to_lowercase();
            let filter = self
                .boss_ui
                .memory_project
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let mut shown = 0_usize;
            let mut remaining = 0_usize;
            let mut rows = Vec::new();
            for (index, record) in feed.records.iter().enumerate() {
                if !memory_record_matches(record, &query, &filter) {
                    continue;
                }
                if shown < feed.visible {
                    rows.push(BossItem::MemoryRecord(index));
                    shown += 1;
                } else {
                    remaining += 1;
                }
            }
            if remaining > 0 {
                rows.push(BossItem::MemoryFooter { remaining });
            }
            return rows;
        }
        let Some(state) = self.boss_ui.states.get(&key) else {
            return Vec::new();
        };
        match tab {
            BossTab::Memory => unreachable!(),
            BossTab::Instructions => {
                use waku_protocol::instruction_pins::InstructionPinState;
                let history = self.boss_ui.pin_history.contains(&key);
                let mut pins: Vec<_> = state
                    .instruction_pins
                    .iter()
                    .filter(|pin| {
                        let live = matches!(
                            pin.state,
                            InstructionPinState::Active | InstructionPinState::Candidate
                        );
                        live != history
                    })
                    .collect();
                pins.sort_by_key(|pin| {
                    (
                        pin.state != InstructionPinState::Candidate,
                        std::cmp::Reverse(pin.updated_at),
                    )
                });
                pins.into_iter()
                    .map(|pin| BossItem::InstructionPin {
                        id: pin.id,
                        revision: pin.revision,
                    })
                    .collect()
            }
            BossTab::Employees => {
                let history = self
                    .boss_ui
                    .employees_view
                    .get(&key)
                    .copied()
                    .unwrap_or_default()
                    == BossEmployeesView::History;
                // An active lookup swaps the roster list for hit rows and
                // the coverage footer; an empty field with every filter
                // unset keeps the finished-roster list.
                if history && self.boss_history_search_active(key) {
                    return self.boss_history_rows(key);
                }
                let mut rows: Vec<BossItem> = self
                    .boss_ui
                    .recent
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|id| self.boss_ui.expired.contains(id) == history)
                    .map(BossItem::Employee)
                    .collect();
                if history {
                    // Retired records left the roster but their tasks stay
                    // readable — they join History below the live roster's
                    // finished rows, oldest standing last.
                    let mut retired: Vec<&waku_protocol::boss::BossEmployee> =
                        state.retired_employees.iter().collect();
                    retired.sort_by_key(|employee| {
                        std::cmp::Reverse(employee.expired_at.unwrap_or(0))
                    });
                    rows.extend(
                        retired
                            .into_iter()
                            .map(|employee| BossItem::Employee(employee.session_id)),
                    );
                }
                rows
            }
            BossTab::Personas => {
                let query = self.boss_ui.persona_query.trim().to_lowercase();
                state
                    .personas
                    .iter()
                    .filter(|persona| persona.id != state.persona_id)
                    .filter(|persona| {
                        query.is_empty() || persona.name.to_lowercase().contains(&query)
                    })
                    .map(|persona| BossItem::Persona(persona.id))
                    .collect()
            }
            BossTab::Plans => {
                let filter = self
                    .boss_ui
                    .plans_filter
                    .get(&key)
                    .copied()
                    .unwrap_or_default();
                let mut plans: Vec<&waku_protocol::boss::BossPlan> = state
                    .planning
                    .iter()
                    .filter(|plan| match filter {
                        // A draft is active while its discussion is live —
                        // the session still on record, not yet archived,
                        // and never finalized.
                        BossPlansFilter::Active => {
                            plan.finalized_at.is_none()
                                && self
                                    .state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == plan.session_id)
                                    .is_some_and(|session| session.archived_at.is_none())
                        }
                        BossPlansFilter::Approved => plan.finalized_at.is_some(),
                        BossPlansFilter::Archived => {
                            plan.finalized_at.is_none()
                                && self
                                    .state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == plan.session_id)
                                    .is_none_or(|session| session.archived_at.is_some())
                        }
                    })
                    .collect();
                plans.sort_by_key(|plan| {
                    std::cmp::Reverse(plan.finalized_at.unwrap_or_else(|| {
                        self.state
                            .sessions
                            .iter()
                            .find(|session| session.id == plan.session_id)
                            .map(|session| session.created_at)
                            .unwrap_or(0)
                    }))
                });
                plans
                    .into_iter()
                    .map(|plan| BossItem::Plan(plan.session_id))
                    .collect()
            }
            BossTab::Deliverables => {
                let filter = self
                    .boss_ui
                    .deliverables_filter
                    .get(&key)
                    .copied()
                    .unwrap_or_default();
                boss_deliverable_rows(state, filter)
            }
            BossTab::Chains => {
                let mut chains: Vec<&EmployeeChain> = state.chains.iter().collect();
                chains.sort_by_key(|chain| {
                    (
                        matches!(
                            chain.status,
                            ChainStatus::Completed | ChainStatus::Cancelled
                        ),
                        std::cmp::Reverse(chain.history.last().map(|entry| entry.at).unwrap_or(0)),
                        chain.id,
                    )
                });
                chains
                    .into_iter()
                    .map(|chain| BossItem::Chain(chain.id))
                    .collect()
            }
        }
    }

    /// Keep the virtualized list in step with the freshly computed rows —
    /// the same prefix splice the Skills list uses, so filter keystrokes
    /// and selection moves keep scroll position.
    fn sync_boss_rows(&mut self, rows: Vec<BossItem>) {
        if self.boss_ui.rows == rows {
            return;
        }
        let prefix = self
            .boss_ui
            .rows
            .iter()
            .zip(rows.iter())
            .take_while(|(cached, fresh)| cached == fresh)
            .count();
        let old_count = self.boss_ui.rows.len();
        self.boss_ui.rows = rows;
        if old_count == 0 {
            self.boss_ui.list.reset(self.boss_ui.rows.len());
        } else {
            self.boss_ui
                .list
                .splice(prefix..old_count, self.boss_ui.rows.len() - prefix);
        }
    }

    pub(super) fn sync_boss_page_rows(&mut self) {
        let Some((key, tab)) = self.boss_ui.page else {
            return;
        };
        let rows = self.boss_page_rows(key, tab);
        self.sync_boss_rows(rows);
    }

    pub(super) fn open_boss_page(
        &mut self,
        key: DaemonKey,
        tab: BossTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boss_ui.pending {
            self.show_toast(tr!("boss.loading"));
            cx.notify();
            return;
        }
        self.session_navigation.visit(
            self.navigation_location(),
            NavigationLocation::BossPage(key, tab),
        );
        self.show_boss_page(key, tab, window, cx);
    }

    pub(super) fn show_boss_page(
        &mut self,
        key: DaemonKey,
        tab: BossTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.boss_experiment_enabled {
            return;
        }
        self.settings_page = None;
        self.projects_page = None;
        self.automations_page = false;
        self.notifications.open = false;
        self.selected_terminal = None;
        self.pending_session_activation = None;
        if self.boss_ui.page.map(|(_, open)| open) == Some(BossTab::Memory)
            && tab != BossTab::Memory
        {
            self.commit_memory_note_editor(cx);
        }
        self.boss_ui.page = Some((key, tab));
        self.boss_ui.last_section.insert(key, tab);
        self.fold_terminals_group_for_navigation();
        // The composer leaves with the workspace — a hold bound to it
        // cancels rather than recording under a replaced screen.
        self.press_to_talk_navigation(cx);
        self.sync_right_panel_owner(cx);
        self.sync_boss_page_rows();
        if tab == BossTab::Memory {
            self.ensure_boss_memory_feed(key, cx);
        }
        if tab == BossTab::Employees {
            // Land on History with a live query or filters and no result —
            // arm the lookup rather than showing an empty hit list.
            self.ensure_boss_history_search(key, cx);
        }
        let focus = self
            .boss_ui
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    fn boss_rotation_notice(&mut self, key: DaemonKey, text: String, cx: &mut Context<Self>) {
        let Some(session_id) = self
            .boss_ui
            .states
            .get(&key)
            .and_then(|state| state.session_id)
        else {
            return;
        };
        if let Some(session) = self.state.session_mut(session_id) {
            session.push_message(MessageRole::System, text);
            self.state.mark_session_dirty(session_id);
            if self.state.selected_session == Some(session_id) {
                self.reset_visible_state();
                self.reset_transcript_rows(self.transcript_row_count());
            }
            self.save();
            cx.notify();
        }
    }

    pub(super) fn send_boss_chat_viewport(
        &mut self,
        next: Option<(DaemonKey, ChatViewport)>,
        cx: &mut Context<Self>,
    ) {
        self.boss_ui.chat_viewport.desired = next;
        self.flush_boss_chat_viewport(cx);
    }

    pub(super) fn flush_boss_chat_viewport(&mut self, cx: &mut Context<Self>) {
        let delivery = &mut self.boss_ui.chat_viewport;
        if delivery.busy {
            return;
        }
        if let Some((key, owner)) = &delivery.owner
            && (owner.is_disconnected()
                || self.daemons.supervisor(*key)
                    .is_none_or(|daemon| !daemon.client().same_connection(owner)))
        {
            delivery.owner = None;
            delivery.acknowledged = None;
            delivery.failures = 0;
        }

        let (key, client) = if let Some((key, client)) = &delivery.owner {
            (*key, client.clone())
        } else if let Some((key, _)) = delivery.desired
            && let Some(daemon) = self.daemons.supervisor(key)
        {
            let client = daemon.client();
            if client.is_disconnected() {
                return;
            }
            (key, client)
        } else {
            return;
        };
        let viewport = delivery.desired
            .filter(|(desired_key, _)| *desired_key == key)
            .map(|(_, viewport)| viewport);
        if viewport.is_some() && viewport == delivery.acknowledged {
            return;
        }

        delivery.owner = Some((key, client.clone()));
        delivery.busy = true;
        // Even an unsuccessful request could have replaced the previous value.
        delivery.acknowledged = None;
        cx.spawn(async move |this, cx| {
            let acknowledged = cx
                .background_executor()
                .spawn(async move {
                    matches!(
                        client.request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::Boss {
                                operation: BossOperation::ChatViewport { viewport },
                            },
                        ),
                        Ok(waku_client::ResponsePayload::Boss {
                            result: BossResult::Saved
                        })
                    )
                })
                .await;
            if !acknowledged {
                let Ok(delay) = this.update(cx, |this, _| {
                    let failures = &mut this.boss_ui.chat_viewport.failures;
                    let delay = Duration::from_millis(100 << *failures);
                    *failures = (*failures + 1).min(4);
                    delay
                }) else {
                    return;
                };
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |this, cx| {
                let delivery = &mut this.boss_ui.chat_viewport;
                delivery.busy = false;
                if acknowledged {
                    delivery.failures = 0;
                    delivery.acknowledged = viewport;
                    if viewport.is_none() {
                        delivery.owner = None;
                    }
                }
                this.flush_boss_chat_viewport(cx);
            });
        })
        .detach();
    }

    pub(super) fn stop_boss_request(
        &mut self,
        key: DaemonKey,
        request_id: Uuid,
        expected_version: u64,
        cx: &mut Context<Self>,
    ) {
        self.boss_request(
            key,
            BossOperation::StopChatRequest { request_id, expected_version },
            BossReply::List,
            cx,
        );
    }

    pub(super) fn boss_request(
        &mut self,
        key: DaemonKey,
        operation: BossOperation,
        reply: BossReply,
        cx: &mut Context<Self>,
    ) {
        if !self.state.boss_experiment_enabled {
            return;
        }
        let opens_chat =
            reply == BossReply::Open && matches!(operation, BossOperation::Open { .. });
        // Open a known chat directly. Deliverables normally wait for the
        // daemon to confirm the pointer their preview is tied to.
        if opens_chat && (self.boss_ui.pending || self.boss_ui.pending_deliverable.is_none()) {
            let identities = self
                .boss_ui
                .states
                .values()
                .map(|state| state.identity.id)
                .collect();
            let state = self.boss_ui.states.get(&key);
            let recorded = state.and_then(|state| state.session_id);
            if let Some(session) = cataloged_boss_open_session(
                &self.state.sessions,
                &identities,
                &self.boss_ui.rotated_chat_drafts,
                recorded,
            )
            .filter(|session| {
                self.boss_ui.pending
                    || state.is_some_and(|state| {
                        session.project_id == state.identity.id
                            && self.boss_ui.projects.contains_key(&session.project_id)
                            && session.workspace == SessionWorkspace::default()
                    })
            }) {
                self.boss_ui.queued_open = None;
                self.request_session_activation(session.id, SessionActivationTransition::Visit, cx);
                return;
            }
        }
        if self.boss_ui.pending {
            // Passive pseudo-project recovery can wait for the next state
            // arrival; it must never use the click's activation shortcut.
            if reply == BossReply::List && matches!(operation, BossOperation::Open { .. }) {
                return;
            }
            if opens_chat {
                self.boss_ui.queued_open = Some((key, operation, self.state.selected_session));
            } else if let BossOperation::HistorySearch { .. } = operation {
                // A lookup submitted mid-flight parks instead of dropping —
                // the next completion re-issues the freshest one.
                self.boss_ui.queued_history_search = Some((key, operation));
            } else if matches!(
                &operation,
                BossOperation::Memory {
                    operation: MemoryOperation::Feed
                }
            ) && reply == BossReply::MemoryFeed
            {
                // A feed refresh behind another request parks the same way —
                // the completion re-issues the freshest one.
                self.boss_ui.queued_memory_feed = Some((key, operation));
            } else if matches!(
                &operation,
                BossOperation::Memory {
                    operation: MemoryOperation::Retract { .. }
                }
            ) && reply == BossReply::MemoryRetract
            {
                // An undo behind another request parks in click order —
                // every retract must reach the daemon.
                self.boss_ui
                    .queued_memory_retract
                    .push_back((key, operation));
            } else {
                // Any remaining operation is a user mutation — a batch
                // archive's members, a save behind an in-flight one —
                // that must not drop. Park it in issue order; each
                // completion re-issues the head of the queue.
                self.boss_ui.queued_ops.push_back((key, operation, reply));
            }
            return;
        }
        let feed_request = matches!(
            &operation,
            BossOperation::Memory {
                operation: MemoryOperation::Feed
            } if reply == BossReply::MemoryFeed
        );
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            let unreachable = tr!("boss.unreachable").to_string();
            match reply {
                BossReply::MemoryFeed => {
                    let feed = self.boss_ui.memory_feed.entry(key).or_default();
                    feed.loading = false;
                    feed.error = Some(unreachable);
                }
                BossReply::HistorySearch => {
                    self.fail_boss_history_search(key, unreachable);
                }
                BossReply::RotationRetry => self.boss_rotation_notice(key, unreachable, cx),
                _ => self.show_toast(tr!("boss.unreachable")),
            }
            cx.notify();
            return;
        };
        let pin_saved = matches!(reply, BossReply::InstructionsSaved)
            .then(|| {
                self.boss_ui.pin_editor.as_ref().map(|editor| {
                    (
                        editor.id,
                        editor.instruction.read(cx).content().to_owned(),
                        editor.condition.read(cx).content().to_owned(),
                        editor.project_id,
                        editor.retire_on,
                    )
                })
            })
            .flatten();
        let saved = matches!(reply, BossReply::Saved)
            .then(|| {
                self.boss_ui.editor.as_ref().map(|editor| {
                    (
                        [
                            &editor.name,
                            &editor.content,
                            &editor.pinned,
                            &editor.buckets,
                        ]
                        .iter()
                        .map(|input| input.read(cx).content().to_owned())
                        .collect::<Vec<_>>(),
                        editor.permissions.clone(),
                    )
                })
            })
            .flatten();
        self.boss_ui.generation = self.boss_ui.generation.wrapping_add(1);
        let generation = self.boss_ui.generation;
        self.boss_ui.pending = true;
        self.boss_ui.pending_reply = Some(reply);
        // An Open's reply navigates only while the surface it was issued
        // from survives — a picker commit or a sidebar click in between
        // means the user moved on and the late reply must not drag them
        // back. A `/clear` follows the same contract: the fresh chat opens
        // only while the composer still shows the chat it replaced.
        self.boss_ui.open_from = if let BossReply::CounselOpen(from) = reply {
            from
        } else if matches!(operation, BossOperation::Open { .. } | BossOperation::Clear) {
            self.state.selected_session
        } else {
            None
        };
        if let BossReply::Finalize(session_id) = reply {
            self.boss_ui.plan_finalizing.insert(session_id);
        }
        if feed_request {
            let feed = self.boss_ui.memory_feed.entry(key).or_default();
            feed.loading = true;
            feed.error = None;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss { operation },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.boss_ui.generation != generation {
                    if let BossReply::Finalize(session_id) = reply {
                        this.boss_ui.plan_finalizing.remove(&session_id);
                    }
                    return;
                }
                this.boss_ui.pending = false;
                this.boss_ui.pending_reply = None;
                if reply == BossReply::MemoryFeed
                    && let Some(feed) = this.boss_ui.memory_feed.get_mut(&key)
                {
                    feed.loading = false;
                }
                // A failed or unexpected Finalize reply restores the
                // session's chip and composer so the user can retry.
                if let BossReply::Finalize(session_id) = reply
                    && !matches!(
                        &result,
                        Ok(waku_client::ResponsePayload::Boss {
                            result: BossResult::PlanFinalized { .. },
                        })
                    )
                {
                    this.boss_ui.plan_finalizing.remove(&session_id);
                }
                match result {
                    Ok(waku_client::ResponsePayload::Boss { result }) => {
                        match result {
                            BossResult::Session { session, project }
                                if matches!(reply, BossReply::CounselOpen(_)) =>
                            {
                                let id = session.id;
                                this.daemons.claim_project(project.id, key);
                                this.boss_ui.projects.insert(project.id, *project);
                                this.daemons.claim_session(id, key);
                                if let Some(existing) =
                                    this.state.sessions.iter_mut().find(|entry| entry.id == id)
                                {
                                    *existing = *session;
                                } else {
                                    this.state.sessions.push(*session);
                                }
                                if let Some(state) = this.boss_ui.states.get_mut(&key) {
                                    state.counsel.session_id = Some(id);
                                }
                                if boss_open_reply_navigates(
                                    this.boss_ui.open_from,
                                    this.state.selected_session,
                                ) {
                                    this.request_session_activation(
                                        id,
                                        SessionActivationTransition::Visit,
                                        cx,
                                    );
                                }
                                this.refresh_boss_state_on(key, cx);
                            }
                            BossResult::Counsel { state } => {
                                let session_id = state.session_id;
                                if let Some(boss) = this.boss_ui.states.get_mut(&key)
                                    && boss.counsel.revision <= state.revision
                                {
                                    boss.counsel = state;
                                }
                                if reply == BossReply::CounselDecision {
                                    if let Some(id) = session_id {
                                        this.ensure_session_loaded(id, cx);
                                    }
                                    this.refresh_boss_state_on(key, cx);
                                }
                            }
                            BossResult::InstructionPins { pins } => {
                                if let (
                                    Some(editor),
                                    Some((id, instruction, condition, project_id, retire_on)),
                                ) = (&mut this.boss_ui.pin_editor, &pin_saved)
                                {
                                    if editor.id == *id {
                                        let accepted = pins.iter().find(|pin| {
                                            id.is_none_or(|id| pin.id == id)
                                                && pin.instruction == instruction.trim()
                                                && pin.retire_when == condition.trim()
                                                && pin.project_id == *project_id
                                                && pin.retire_on == *retire_on
                                        });
                                        if let Some(pin) = accepted {
                                            let unchanged = editor.instruction.read(cx).content()
                                                == instruction
                                                && editor.condition.read(cx).content() == condition
                                                && editor.project_id == *project_id
                                                && editor.retire_on == *retire_on;
                                            editor.id = Some(pin.id);
                                            editor.revision = pin.revision;
                                            if unchanged {
                                                this.boss_ui.pin_editor = None;
                                            }
                                        }
                                    }
                                }
                            }
                            BossResult::PlanRejected { error } => {
                                this.show_toast(tr!("boss.failed", error = error.detail));
                                if let BossReply::Finalize(session_id) = reply {
                                    this.plan_docs.remove(&session_id);
                                    if let Some(plan_file) = this
                                        .state
                                        .sessions
                                        .iter()
                                        .find(|session| session.id == session_id)
                                        .and_then(|session| session.planning.as_ref())
                                        .map(|planning| planning.plan_file.clone())
                                    {
                                        this.ensure_plan_doc(key, session_id, &plan_file, true, cx);
                                    }
                                }
                            }
                            BossResult::State { state } => {
                                if let (Some(editor), Some((values, _))) =
                                    (&mut this.boss_ui.editor, &saved)
                                {
                                    if editor.persona.is_nil()
                                        && let Some(persona) =
                                            state.personas.iter().rev().find(|persona| {
                                                persona.name == values[0].trim()
                                                    && persona.markdown == values[1]
                                            })
                                    {
                                        editor.persona = persona.id;
                                    }
                                }
                                let _ = this.boss_tx.send((key, state));
                                signal_event_pump(&this.event_wake_tx);
                            }
                            BossResult::Session { session, project }
                                if matches!(
                                    reply,
                                    BossReply::Open | BossReply::Clear | BossReply::List
                                ) =>
                            {
                                this.daemons.claim_project(project.id, key);
                                this.boss_ui.projects.insert(project.id, *project);
                                // An Open answered before the pointer commit
                                // can carry the retired chat itself — only a
                                // live session is a swap destination, so the
                                // reply never regresses the pointer or records
                                // a backwards new→old swap.
                                let rotated_from = if session.planning.is_none()
                                    && session.archived_at.is_none()
                                    && this.resolve_boss_chat_session(session.id) == session.id
                                {
                                    this.boss_ui
                                        .states
                                        .get_mut(&key)
                                        .and_then(|state| state.session_id.replace(session.id))
                                        .filter(|old| *old != session.id)
                                } else {
                                    None
                                };
                                let id = session.id;
                                if let Some(from) = rotated_from {
                                    if reply == BossReply::Clear {
                                        // The reply can reach the client before the
                                        // updated Boss document. Drop the old timeline
                                        // before activating the fresh transcript.
                                        if let Some(state) = this.boss_ui.states.get_mut(&key) {
                                            state.chat_timeline = Default::default();
                                            state.chat_appearances.clear();
                                            state.chat_read_position = None;
                                        }
                                        this.boss_ui.reply_drafts.remove(&key);
                                        if this.boss_ui.chat_reading.session == Some(from) {
                                            this.boss_ui.chat_reading = Default::default();
                                        }
                                    }
                                    // An Open answer can beat the pushed
                                    // state to the swap — carry the pad and
                                    // the draft over here too so no ordering
                                    // strands them.
                                    this.migrate_voice_scratchpad(from, id);
                                    this.migrate_boss_composer_draft(from, id, cx);
                                    this.migrate_boss_queue_drain(from, id);
                                }
                                this.daemons.claim_session(id, key);
                                if session.detail_loaded {
                                    if let Some(existing) =
                                        this.state.sessions.iter_mut().find(|entry| entry.id == id)
                                    {
                                        *existing = *session;
                                    } else {
                                        this.state.sessions.push(*session);
                                    }
                                } else {
                                    // Open returns a list projection for an
                                    // existing chat. Preserve resident details
                                    // and rotation links, just as catalog sync does.
                                    let runtime_ids: HashSet<_> =
                                        this.runtimes.keys().copied().collect();
                                    super::runtime::merge_remote_session_catalog(
                                        &mut this.state.sessions,
                                        vec![*session],
                                        |_| false,
                                        |id| runtime_ids.contains(&id),
                                        false,
                                        &HashSet::new(),
                                    );
                                }
                                let navigates = matches!(reply, BossReply::Open | BossReply::Clear)
                                    && boss_open_reply_navigates(
                                        this.boss_ui.open_from,
                                        this.state.selected_session,
                                    );
                                this.reconcile_boss_chat_refresh(cx);
                                if navigates {
                                    this.request_session_activation(
                                        id,
                                        SessionActivationTransition::Visit,
                                        cx,
                                    );
                                }
                            }
                            BossResult::PlanFinalized { .. }
                                if matches!(reply, BossReply::Finalize(_)) =>
                            {
                                this.chat_with_boss(key, cx);
                                this.refresh_boss_state_on(key, cx);
                            }
                            BossResult::HistorySearch { result }
                                if matches!(reply, BossReply::HistorySearch) =>
                            {
                                this.apply_boss_history_search(key, result);
                            }
                            BossResult::Memory { feed, .. } if reply == BossReply::MemoryFeed => {
                                let records = feed
                                    .as_ref()
                                    .and_then(|feed| feed.get("records"))
                                    .and_then(|records| records.as_array())
                                    .cloned()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .filter_map(|value| {
                                        serde_json::from_value::<MemoryFeedRecord>(value).ok()
                                    })
                                    .collect::<Vec<_>>();
                                this.apply_boss_memory_feed(key, records, cx);
                            }
                            BossResult::Memory { retracted, .. }
                                if reply == BossReply::MemoryRetract =>
                            {
                                let pending = this.boss_ui.pending_memory_retracts.pop_front();
                                if retracted.is_some()
                                    && let Some((retract_key, bucket, note_id)) = pending
                                {
                                    this.boss_ui.retracted_memory.insert((
                                        retract_key,
                                        bucket.clone(),
                                        note_id.clone(),
                                    ));
                                    if let Some(feed) =
                                        this.boss_ui.memory_feed.get_mut(&retract_key)
                                    {
                                        feed.records.retain(|record| {
                                            !(record.bucket_id == bucket && record.id == note_id)
                                        });
                                        feed.pending_refresh.retain(|record| {
                                            !(record.bucket_id == bucket && record.id == note_id)
                                        });
                                    }
                                    this.refresh_memory_note_status();
                                    this.show_success_toast(tr!("boss.memory_removed_toast"));
                                }
                            }
                            _ => {}
                        }
                        if matches!(reply, BossReply::Saved) {
                            if let (Some(editor), Some((values, permissions))) =
                                (&mut this.boss_ui.editor, saved)
                            {
                                editor.original = values;
                                editor.original_permissions = permissions;
                            }
                            let saved_persona =
                                this.boss_ui.editor.as_ref().map(|editor| editor.persona);
                            if !this.boss_editor_dirty(cx) {
                                this.boss_ui.editor = None;
                            }
                            if let Some(persona) = saved_persona.filter(|id| !id.is_nil()) {
                                this.boss_ui.personas_selected.insert(key, persona);
                            }
                            this.show_toast(tr!("boss.saved"));
                            this.refresh_boss_state_on(key, cx);
                        }
                        if matches!(
                            reply,
                            BossReply::Instructions | BossReply::InstructionsSaved
                        ) {
                            this.refresh_boss_state_on(key, cx);
                        }
                        if matches!(reply, BossReply::PersonaDefault) {
                            this.show_toast(tr!("boss.default_saved"));
                        }
                        if matches!(reply, BossReply::BaseChoice) {
                            this.show_toast(tr!("boss.base_choice_saved"));
                        }
                        if matches!(reply, BossReply::Clear) {
                            this.boss_ui.chat_working_since.remove(&key);
                            this.boss_ui.chat_retry.remove(&key);
                            this.show_success_toast(tr!("boss.cleared"));
                            // The Session arm above already landed the swap;
                            // this pull keeps the roster and pointers honest
                            // while the daemon's pushes are still in flight.
                            this.refresh_boss_state_on(key, cx);
                        }
                        if matches!(reply, BossReply::Resume) {
                            this.show_success_toast(tr!("boss.resume_queued"));
                            // The pushed revision lands the same refresh —
                            // this pull just beats it so the control
                            // disappears with the confirmation.
                            this.refresh_boss_state_on(key, cx);
                        }
                    }
                    Ok(_) if reply == BossReply::RotationRetry => {
                        this.boss_rotation_notice(
                            key,
                            tr!("boss.unexpected_response").to_string(),
                            cx,
                        );
                    }
                    Ok(_) => this.show_toast(tr!("boss.unexpected_response")),
                    Err(error) => {
                        let error = error.to_string();
                        if reply == BossReply::RotationRetry {
                            this.boss_rotation_notice(
                                key,
                                tr!("boss.failed", error = error).to_string(),
                                cx,
                            );
                        } else if reply == BossReply::MemoryFeed {
                            let feed = this.boss_ui.memory_feed.entry(key).or_default();
                            feed.loading = false;
                            feed.error = Some(error);
                        } else if reply == BossReply::HistorySearch {
                            this.fail_boss_history_search(key, error);
                        } else if reply == BossReply::MemoryRetract {
                            let pending = this.boss_ui.pending_memory_retracts.pop_front();
                            // "Already retracted" and "unknown note" both
                            // leave the bucket without the record — the
                            // undo's end state — so the card settles rather
                            // than nagging about a race it already won.
                            if let Some((retract_key, bucket, note_id)) = pending {
                                if error.contains("retracted")
                                    || error.contains("unknown memory note")
                                {
                                    this.boss_ui.retracted_memory.insert((
                                        retract_key,
                                        bucket,
                                        note_id,
                                    ));
                                } else {
                                    this.show_toast(tr!("boss.failed", error = error.clone()));
                                }
                            } else {
                                this.show_toast(tr!("boss.failed", error = error.clone()));
                            }
                        } else {
                            this.show_toast(tr!("boss.failed", error = error.clone()));
                        }
                    }
                }
                // A boss-chat click parked its Open while this request held
                // the pipe — re-issue it now the pipe is free. If result
                // handling already started another request, the parked op
                // stays parked and the next completion retries.
                if !this.boss_ui.pending
                    && let Some((queued_key, operation, from)) = this.boss_ui.queued_open.take()
                {
                    // The click that parked this open was issued on a surface
                    // the user has since left — re-issuing would yank them
                    // back to a chat they navigated away from. A selection
                    // that moved to the recorded chat's live replacement is
                    // the rotation repointing underneath, not a departure.
                    let identities: HashSet<Uuid> = this
                        .boss_ui
                        .states
                        .values()
                        .map(|state| state.identity.id)
                        .collect();
                    if queued_boss_open_still_applies(
                        &this.state.sessions,
                        &identities,
                        &this.boss_ui.rotated_chat_drafts,
                        from,
                        this.state.selected_session,
                    ) {
                        this.boss_request(queued_key, operation, BossReply::Open, cx);
                    }
                }
                if !this.boss_ui.pending
                    && let Some((queued_key, operation)) = this.boss_ui.queued_history_search.take()
                {
                    this.boss_request(queued_key, operation, BossReply::HistorySearch, cx);
                }
                if !this.boss_ui.pending
                    && let Some((queued_key, operation)) = this.boss_ui.queued_memory_feed.take()
                {
                    this.boss_request(queued_key, operation, BossReply::MemoryFeed, cx);
                }
                if !this.boss_ui.pending
                    && let Some((queued_key, operation)) =
                        this.boss_ui.queued_memory_retract.pop_front()
                {
                    this.boss_request(queued_key, operation, BossReply::MemoryRetract, cx);
                }
                // Parked mutations drain last: a navigation or refresh
                // parked after them still goes first, and the batch —
                // say a multi-select archive's members — trickles out
                // one per completion until the queue empties.
                if !this.boss_ui.pending
                    && let Some((queued_key, operation, queued_reply)) =
                        this.boss_ui.queued_ops.pop_front()
                {
                    this.boss_request(queued_key, operation, queued_reply, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The unified Memory Records feed — issued on every Memory visit so
    /// the page re-checks for newer notes. The merge decides whether the
    /// fresh page applies now or waits behind "New memories available".
    fn ensure_boss_memory_feed(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        if !self.state.boss_experiment_enabled
            || self
                .boss_ui
                .memory_feed
                .get(&key)
                .is_some_and(|feed| feed.loading)
        {
            return;
        }
        self.boss_ui.memory_feed.entry(key).or_default().loading = true;
        self.boss_request(
            key,
            BossOperation::Memory {
                operation: MemoryOperation::Feed,
            },
            BossReply::MemoryFeed,
            cx,
        );
    }

    /// Whether a transcript memory card's note is gone from its bucket —
    /// the daemon-settled marker, a retract confirmed this run, or a
    /// loaded feed that no longer lists the record. A parked feed refresh
    /// still counts as present: additions waiting behind "New memories
    /// available" are not proof of removal.
    pub(super) fn memory_card_removed(
        &self,
        key: DaemonKey,
        card: &waku_protocol::model::MemoryRecordCard,
    ) -> bool {
        if self.boss_ui.retracted_memory.contains(&(
            key,
            card.bucket_id.clone(),
            card.note_id.clone(),
        )) {
            return true;
        }
        let Some(feed) = self.boss_ui.memory_feed.get(&key) else {
            return false;
        };
        // A feed fetched before the note existed cannot testify either
        // way — only a fetch at or after its record time can call it gone.
        feed.loaded
            && feed
                .refreshed_at
                .is_some_and(|refreshed| refreshed >= card.created_at)
            && !feed
                .records
                .iter()
                .chain(feed.pending_refresh.iter())
                .any(|record| record.bucket_id == card.bucket_id && record.id == card.note_id)
    }

    /// The memory card's Undo: retract the note from its bucket and settle
    /// the card in this transcript — `session_id` names the transcript so
    /// the daemon patches the persisted marker in place.
    pub(super) fn retract_memory_record(
        &mut self,
        session_id: Uuid,
        card: waku_protocol::model::MemoryRecordCard,
        cx: &mut Context<Self>,
    ) {
        let key = self.daemons.session_owner(session_id);
        self.boss_ui.pending_memory_retracts.push_back((
            key,
            card.bucket_id.clone(),
            card.note_id.clone(),
        ));
        self.boss_request(
            key,
            BossOperation::Memory {
                operation: MemoryOperation::Retract {
                    bucket: Some(card.bucket_id.clone()),
                    project: None,
                    note_id: card.note_id.clone(),
                    session: Some(session_id),
                },
            },
            BossReply::MemoryRetract,
            cx,
        );
    }

    /// Merge one `Feed` reply into the host's browse state. Pure additions
    /// park behind "New memories available" so a row being read never
    /// shifts; removals and rewrites apply immediately — a record the user
    /// lost access to must not linger.
    fn apply_boss_memory_feed(
        &mut self,
        key: DaemonKey,
        fresh: Vec<MemoryFeedRecord>,
        cx: &mut Context<Self>,
    ) {
        {
            let feed = self.boss_ui.memory_feed.entry(key).or_default();
            feed.loading = false;
            feed.error = None;
            feed.refreshed_at = Some(unix_time());
            if !feed.loaded {
                feed.records = fresh;
                feed.loaded = true;
            } else {
                let fresh_keys: HashSet<String> = fresh.iter().map(MemoryFeedRecord::key).collect();
                let current_keys: HashSet<String> =
                    feed.records.iter().map(MemoryFeedRecord::key).collect();
                if fresh_keys == current_keys {
                    // Identical corpus — nothing to do beyond clearing a
                    // stale "new memories" marker.
                    feed.pending_refresh.clear();
                } else if current_keys.is_subset(&fresh_keys) {
                    feed.pending_refresh = fresh;
                } else {
                    feed.records = fresh;
                    feed.pending_refresh.clear();
                    feed.expanded.retain(|key| fresh_keys.contains(key));
                }
            }
            // A project choice the fresh corpus no longer represents clears
            // to All projects — surfaced, never silent.
            let filter = self
                .boss_ui
                .memory_project
                .get(&key)
                .cloned()
                .unwrap_or_default();
            if filter != MemoryProjectFilter::All
                && !memory_project_options(&feed.records)
                    .iter()
                    .any(|(option, _)| *option == filter)
            {
                self.boss_ui.memory_project.remove(&key);
                feed.filter_notice = Some(tr!("boss.memory_filter_cleared"));
            }
        }
        // A record that left the corpus — deleted, or no longer accessible
        // — takes its pending notes with it.
        self.prune_memory_feedback(key, cx);
        self.sync_boss_page_rows();
        cx.notify();
    }

    /// Swap in the parked refresh — the "New memories available" action —
    /// and return the list to the beginning.
    fn apply_pending_memory_feed(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        {
            let Some(feed) = self.boss_ui.memory_feed.get_mut(&key) else {
                return;
            };
            if feed.pending_refresh.is_empty() {
                return;
            }
            feed.records = std::mem::take(&mut feed.pending_refresh);
            feed.visible = MEMORY_FEED_PAGE;
            let keys: HashSet<String> = feed.records.iter().map(MemoryFeedRecord::key).collect();
            feed.expanded.retain(|key| keys.contains(key));
        }
        self.prune_memory_feedback(key, cx);
        self.sync_boss_page_rows();
        self.boss_ui.list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    /// A search or project change restarts the browse — first page, top of
    /// the list, and any stale cleared-filter notice dismissed.
    pub(super) fn reset_boss_memory_view(&mut self, cx: &mut Context<Self>) {
        let Some((key, tab)) = self.boss_ui.page else {
            return;
        };
        if tab != BossTab::Memory {
            return;
        }
        if let Some(feed) = self.boss_ui.memory_feed.get_mut(&key) {
            feed.visible = MEMORY_FEED_PAGE;
            feed.filter_notice = None;
        }
        self.sync_boss_page_rows();
        self.boss_ui.list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    pub(super) fn boss_chat_key(&self) -> Option<DaemonKey> {
        self.boss_chat_key_for(self.selected_session()?)
    }

    pub(super) fn boss_chat_key_for(&self, session: &AgentSession) -> Option<DaemonKey> {
        if !self.state.boss_experiment_enabled {
            return None;
        }
        let id = session.id;
        let identity =
            (session.boss_managed && session.planning.is_none()).then_some(session.project_id);
        self.boss_ui.states.iter().find_map(|(key, state)| {
            // Keep the mounted predecessor a Boss chat while the catalog
            // and successor hydration catch up with the new pointer.
            is_boss_chat_surface(state, id, identity).then_some(*key)
        })
    }

    /// The boss owning the selected session's surface beyond the chat
    /// itself — a planning session or deliverable page lives in the
    /// boss-minted project, so the project maps straight back to its owner
    /// the way `surface_boss_key` resolves composer pools. `None` outside
    /// boss surfaces.
    pub(super) fn selected_surface_boss_key(&self) -> Option<DaemonKey> {
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| Some(session.id) == self.state.selected_session)?;
        self.boss_key_for_project(session.project_id)
    }

    /// ⌘N's recency stamps: a user send to a boss chat marks that boss the
    /// fresher destination; one that starts a New Task draft marks the page
    /// instead. Callers gate on `!submission.hidden`, so system nudges and
    /// continuations never count as either.
    pub(super) fn note_user_message_target(&mut self, session_id: Uuid) {
        if let Some(project_id) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id && !session.incognito)
            .map(|session| session.project_id)
        {
            self.state.record_project_access(project_id);
        }

        let boss_key = self
            .boss_ui
            .states
            .iter()
            .find_map(|(key, state)| (state.session_id == Some(session_id)).then_some(*key));
        if let Some(key) = boss_key {
            self.boss_last_message = Some((key, unix_time()));
            return;
        }
        let draft_started = self.state.sessions.iter().any(|session| {
            session.id == session_id
                && !session.has_started()
                && !session.is_side_chat()
                && !self.session_is_boss_managed(session)
        });
        if draft_started {
            self.new_task_last_started_at = Some(unix_time());
        }
    }

    /// The daemon whose boss chat a user message last landed on, when it is
    /// fresher than the last task the user started from the New Task page —
    /// ⌘N's tie-break between the two destinations.
    pub(super) fn boss_message_outranks_new_task(&self) -> Option<DaemonKey> {
        let (key, at) = self.boss_last_message?;
        (at > self.new_task_last_started_at.unwrap_or(0)).then_some(key)
    }

    /// The boss a project-list row stands for: boss workspaces live outside
    /// `state.projects`, but the daemon mints their project id from the boss
    /// identity, so the id maps straight back to its owner — `None` unless
    /// the boss chat has actually opened its workspace.
    pub(super) fn boss_key_for_project(&self, project_id: Uuid) -> Option<DaemonKey> {
        if !self.boss_ui.projects.contains_key(&project_id) {
            return None;
        }
        self.boss_ui
            .states
            .iter()
            .find_map(|(key, state)| (state.identity.id == project_id).then_some(*key))
    }

    /// The project rows a picker adds for each live boss chat: the boss's
    /// private workspace, renamed to its identity so the row and the search
    /// read as the boss rather than a scratch directory.
    pub(super) fn boss_switcher_projects(&self) -> Vec<Project> {
        self.boss_ui
            .states
            .values()
            .filter_map(|state| {
                let mut project = self.boss_ui.projects.get(&state.identity.id)?.clone();
                project.name = state.identity.name.clone();
                Some(project)
            })
            .collect()
    }

    /// An armed command or a parked submission can outlive the boss chat it
    /// names: rotation archives the session and publishes its replacement
    /// while the boss document's pointer is still in flight, and the daemon
    /// refuses sends to the retired chat. Retarget retired boss chats to
    /// the live replacement so the send reaches the active session; every
    /// other id passes through.
    pub(super) fn resolve_boss_chat_session(&self, session_id: Uuid) -> Uuid {
        let identities: HashSet<Uuid> = self
            .boss_ui
            .states
            .values()
            .map(|state| state.identity.id)
            .collect();
        live_boss_chat_session(
            &self.state.sessions,
            &identities,
            &self.boss_ui.rotated_chat_drafts,
            session_id,
        )
    }

    /// `resolve_boss_chat_session` narrowed to destinations the catalog can
    /// land on — the live replacement's id when a retired chat's successor
    /// is already present, `None` for a live chat, an unrelated session, or
    /// a replacement whose row has not been pushed yet.
    pub(super) fn live_boss_chat_target(&self, session_id: Uuid) -> Option<Uuid> {
        let identities: HashSet<Uuid> = self
            .boss_ui
            .states
            .values()
            .map(|state| state.identity.id)
            .collect();
        let resolved = boss_chat_activation_target(
            &self.state.sessions,
            &identities,
            &self.boss_ui.rotated_chat_drafts,
            session_id,
        );
        (resolved != session_id).then_some(resolved)
    }

    /// The boss-side identity of a managed session: an employee's persona
    /// identity, or the boss's own for its chat and planning sessions.
    /// Plain tasks get `None`.
    pub(super) fn boss_session_identity(&self, session_id: Uuid) -> Option<BossIdentity> {
        if let Some(identity) = self.boss_ui.identities.get(&session_id) {
            return Some(identity.clone());
        }
        boss_state_owning_session(&self.boss_ui.states, session_id)
            .map(|state| state.identity.clone())
    }

    /// The `(daemon, identity, job title)` a managed session's top bar
    /// draws — the boss's own for its chat session, the employee's for
    /// theirs. `None` for unmanaged sessions and daemons that have not
    /// reported Boss state yet.
    pub(super) fn managed_session_meta(
        &self,
        session_id: Uuid,
    ) -> Option<(DaemonKey, BossIdentity, String)> {
        self.boss_ui.states.iter().find_map(|(key, state)| {
            if state.session_id == Some(session_id) {
                return Some((*key, state.identity.clone(), tr!("boss.group")));
            }
            if state.counsel.session_id == Some(session_id)
                && let Some(identity) = &state.counsel.identity
            {
                return Some((*key, identity.clone(), tr!("counsel.title")));
            }
            state
                .employees
                .iter()
                .find(|employee| employee.session_id == session_id)
                .map(|employee| (*key, employee.identity.clone(), employee.job_title.clone()))
        })
    }

    /// Whether the session belongs to a boss — its chat or a summoned
    /// employee — including after the employee left the roster. The
    /// session's `boss_managed` stamp survives retirement, where
    /// `managed` membership does not; the set still answers for daemons
    /// that predate the stamp.
    pub(super) fn session_is_boss_managed(&self, session: &AgentSession) -> bool {
        self.state.boss_experiment_enabled
            && (session.boss_managed || self.boss_ui.managed.contains(&session.id))
    }

    /// Whether the session is a boss-owned surface rather than an
    /// employee's task — the boss's own chat or a managed session in a
    /// boss-owned kind. The boss chat never joins `managed`, so it
    /// matches on the boss state's `session_id`; managed kinds read
    /// through `session_kind_is_boss_owned`.
    pub(super) fn session_is_boss_owned(&self, session: &AgentSession) -> bool {
        if !self.state.boss_experiment_enabled {
            return false;
        }
        self.boss_ui.request_sessions.contains(&session.id)
            || self.boss_ui.states.values().any(|state| {
                state.session_id == Some(session.id) || state.counsel.session_id == Some(session.id)
            })
            || Self::session_kind_is_boss_owned(session)
    }

    /// Managed-session kinds that are boss surfaces rather than employee
    /// tasks. Planning sessions read the `planning` marker on the session
    /// skeleton, so `session_is_boss_owned` covers planning transcripts
    /// without a hydrate.
    fn session_kind_is_boss_owned(session: &AgentSession) -> bool {
        session.is_planning()
    }

    /// Whether the session is a summoned employee — managed by a boss but
    /// not one of the boss's own surfaces (its chat, a planning session).
    /// The `boss_managed` stamp keeps retired employees covered after they
    /// leave the daemon's roster.
    pub(super) fn session_is_employee(&self, session: &AgentSession) -> bool {
        employee_session(
            session,
            &self.boss_ui.managed,
            self.boss_ui.request_sessions.contains(&session.id)
                || self.boss_ui.states.values().any(|state| state.session_id == Some(session.id)),
            self.state.boss_experiment_enabled,
        )
    }

    pub(super) fn panel_employee_session(&self, session_id: Uuid) -> Option<&AgentSession> {
        self.state.sessions.iter().find(|session| {
            session.id == session_id
                && !session.is_side_chat()
                && self.session_is_employee(session)
                && !self.session_is_boss_owned(session)
                && !self.session_is_retired_boss_chat(session)
        })
    }

    pub(super) fn employee_panel_boss(&self, session_id: Uuid) -> Option<(DaemonKey, Uuid)> {
        if !self.state.employee_chats_in_boss_panel || !self.state.boss_experiment_enabled {
            return None;
        }
        self.panel_employee_session(session_id)?;
        let key = self.daemons.session_owner(session_id);
        let boss_id = self.resolve_boss_chat_session(self.boss_ui.states.get(&key)?.session_id?);
        self.state
            .sessions
            .iter()
            .any(|boss| boss.id == boss_id && self.boss_chat_key_for(boss) == Some(key))
            .then_some((key, boss_id))
    }

    /// Whether the session is a Boss chat a rotation retired — an archived
    /// boss-managed session in a boss's own workspace, whatever the
    /// document's pointer still says. Distinct from an archived employee:
    /// the predecessor is history inside the live chat, never a surface to
    /// restore.
    pub(super) fn session_is_retired_boss_chat(&self, session: &AgentSession) -> bool {
        is_retired_boss_chat(
            session,
            &self
                .boss_ui
                .states
                .values()
                .map(|state| state.identity.id)
                .collect(),
        )
    }

    /// Whether the session is an archived employee task — the read the
    /// activation path's restore decision and the top bar's Archived chip
    /// share.
    pub(super) fn session_is_archived_employee(&self, session: &AgentSession) -> bool {
        archived_employee_session(
            session,
            &self.boss_ui.managed,
            self.boss_ui.request_sessions.contains(&session.id)
                || self.boss_ui.states.values().any(|state| state.session_id == Some(session.id)),
            self.state.boss_experiment_enabled,
        )
    }

    pub(super) fn managed_session_is_boss(&self, key: DaemonKey, session_id: Uuid) -> bool {
        self.boss_ui
            .states
            .get(&key)
            .is_some_and(|state| state.session_id == Some(session_id))
    }

    /// Rename the managed session's identity — the boss through `Rename`,
    /// an employee through `RenameEmployee` — so the sidebar, top bar, and
    /// session title all move together.
    pub(super) fn rename_managed_session(
        &mut self,
        session_id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some((key, identity, _)) = self.managed_session_meta(session_id) else {
            return;
        };
        if identity.name == name {
            return;
        }
        let is_counsel = self
            .boss_ui
            .states
            .get(&key)
            .is_some_and(|state| state.counsel.session_id == Some(session_id));
        let operation = if is_counsel {
            BossOperation::Counsel {
                action: waku_protocol::counsel::CounselOperation::Rename { name },
            }
        } else if self.managed_session_is_boss(key, session_id) {
            BossOperation::Rename { name }
        } else {
            BossOperation::RenameEmployee { session_id, name }
        };
        self.boss_request(key, operation, BossReply::List, cx);
    }

    pub(super) fn chat_with_boss(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        if !self.state.boss_experiment_enabled {
            return;
        }
        // Leave the current deliverable mounted until session activation
        // records the departure. Clearing its arm here makes history see
        // the covered chat instead of the page the user is leaving.
        // Activation owns the page's unmount and composer draft handoff.
        self.boss_ui.pending_deliverable = None;
        self.sync_composer_placeholder(cx);
        self.open_boss_chat(key, cx);
    }

    fn open_boss_chat(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        let provider = self
            .selected_session()
            .map(|session| session.provider)
            .unwrap_or(ProviderKind::Codex);
        let model = self
            .selected_session()
            .and_then(|session| session.model.clone());
        let mode = self
            .selected_session()
            .map(|session| session.runtime_mode)
            .unwrap_or(self.state.last_runtime_mode);
        self.boss_request(
            key,
            BossOperation::Open {
                provider,
                model,
                mode,
            },
            BossReply::Open,
            cx,
        );
    }

    fn boss_editor_dirty(&self, cx: &App) -> bool {
        let Some(editor) = &self.boss_ui.editor else {
            return false;
        };
        let values = [
            &editor.name,
            &editor.content,
            &editor.pinned,
            &editor.buckets,
        ]
        .iter()
        .map(|input| input.read(cx).content().to_owned())
        .collect::<Vec<_>>();
        values != editor.original
            || editor.default_purpose != editor.original_default_purpose
            || editor.icon != editor.original_icon
            || serde_json::to_value(&editor.permissions).ok()
                != serde_json::to_value(&editor.original_permissions).ok()
    }

    /// The persona form the detail pane's Edit action opens. `persona` is
    /// `None` for a new role; every field the existing editor carried is
    /// editable — name, instructions, pinned documents, bucket and
    /// integration grants, delegation, computer use, and the icon.
    fn edit_boss_persona(
        &mut self,
        key: DaemonKey,
        persona: Option<BossPersona>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boss_ui.pending {
            self.show_toast(tr!("boss.loading"));
            cx.notify();
            return;
        }
        if self.boss_editor_dirty(cx) {
            self.show_toast(tr!("boss.save_first"));
            cx.notify();
            return;
        }
        let mut input = |label: String, value: String, multiline: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(window, cx)
                    .tab_index(0)
                    .accessibility_label(label);
                if multiline {
                    input = input.multi_line().auto_height().max_lines(16);
                }
                input.set_content(value, cx);
                input
            })
        };
        let pinned = persona
            .as_ref()
            .map(|entry| entry.pinned_files.join("\n"))
            .unwrap_or_default();
        let permissions = persona
            .as_ref()
            .map(|entry| entry.permissions.clone())
            .unwrap_or_default();
        let icon = persona.as_ref().and_then(|entry| entry.icon);
        let buckets = permissions.bucket_ids.join("\n");
        let name_value = persona
            .as_ref()
            .map(|entry| entry.name.clone())
            .unwrap_or_default();
        // A shipped default's editor owns only the appended
        // customization — the shipped base stays read-only in the
        // detail pane and reattaches on save, so an edit can never
        // fork or lose the default itself.
        let canonical_role = persona.as_ref().and_then(|entry| {
            self.boss_ui
                .states
                .get(&key)
                .and_then(|state| state.persona_default_role(entry.id))
        });
        let content = persona
            .as_ref()
            .map(|entry| match canonical_role {
                Some(role) => shipped_persona_prefix(role, &entry.markdown)
                    .map(|(_, customization)| customization.to_owned())
                    .unwrap_or_else(|| entry.markdown.clone()),
                None => entry.markdown.clone(),
            })
            .unwrap_or_default();
        let original = vec![
            name_value.clone(),
            content.clone(),
            pinned.clone(),
            buckets.clone(),
        ];
        let name = input(tr!("boss.name_path"), name_value, false, cx);
        let content = input(tr!("boss.markdown"), content, true, cx);
        let pinned = input(tr!("boss.pinned_files"), pinned, true, cx);
        let buckets = input(tr!("boss.persona_buckets"), buckets, true, cx);
        let focus = name.read(cx).focus();
        self.boss_ui.editor = Some(BossEditor {
            key,
            persona: persona.as_ref().map(|entry| entry.id).unwrap_or_default(),
            name,
            content,
            pinned,
            buckets,
            original,
            original_permissions: permissions.clone(),
            icon,
            original_icon: icon,
            default_purpose: persona.as_ref().and_then(|entry| entry.default_purpose),
            original_default_purpose: persona.as_ref().and_then(|entry| entry.default_purpose),
            integrations: self
                .daemons
                .supervisor(key)
                .map(|supervisor| {
                    supervisor
                        .settings()
                        .integrations
                        .iter()
                        .map(|setting| setting.id.clone())
                        .collect()
                })
                .unwrap_or_default(),
            permissions,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn save_boss_document(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.boss_ui.editor else {
            return;
        };
        let key = editor.key;
        let name = editor.name.read(cx).content().trim().to_owned();
        let content = editor.content.read(cx).content().to_owned();
        let mut permissions = editor.permissions.clone();
        permissions.bucket_ids = lines(editor.buckets.read(cx).content());
        self.boss_request(
            key,
            BossOperation::UpsertPersona {
                persona: BossPersonaUpsert {
                    default_purpose: Some(editor.default_purpose),
                    id: editor.persona,
                    name,
                    markdown: content,
                    pinned_files: lines(editor.pinned.read(cx).content()),
                    permissions,
                    // The editor tracks the icon itself — always
                    // replace rather than preserve.
                    icon: Some(editor.icon),
                },
            },
            BossReply::Saved,
            cx,
        );
    }

    /// The selected session's queued-employee record and the daemon that
    /// owns it. The tail card exists exactly while this resolves — a ticket
    /// leaving `Queued` (dispatch, stop, expiry) drops the row, and the
    /// fold's fade retention handles the exit.
    pub(super) fn selected_queued_employee(
        &self,
    ) -> Option<(DaemonKey, &waku_protocol::boss::BossEmployee)> {
        let session_id = self.transcript_session_id()?;
        self.boss_ui.states.iter().find_map(|(key, state)| {
            state
                .employees
                .iter()
                .find(|employee| {
                    employee.session_id == session_id
                        && employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Queued
                })
                .map(|employee| (*key, employee))
        })
    }

    /// The queued card's display model for the selected session — `None`
    /// once the ticket is past the queue (the fading ghost renders from
    /// `QueuedCardFade` instead).
    pub(super) fn queued_employee_card(&self) -> Option<QueuedEmployeeCard> {
        let (key, employee) = self.selected_queued_employee()?;
        let state = self.boss_ui.states.get(&key)?;
        let position = boss_queue_position(state, employee.session_id);
        let (phase, headline, secondary) = queued_card_copy(
            employee,
            position,
            self.boss_ui
                .start_now_pending
                .contains(&employee.session_id),
        );
        Some(QueuedEmployeeCard {
            key,
            session_id: employee.session_id,
            phase,
            headline,
            secondary,
        })
    }

    /// The card's direct "Start now" — the human's `startNow` control op,
    /// not a prompt: the daemon commits the force flag on the ticket and
    /// the summon scheduler stays the single dispatch winner. The press is
    /// committed locally at once so the button settles into `Starting`
    /// before the ticket's flag or the reply lands; a request failure
    /// restores the waiting card with the error surfaced.
    pub(super) fn start_queued_employee_now(
        &mut self,
        key: DaemonKey,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            return;
        };
        self.boss_ui.start_now_pending.insert(session_id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss {
                            operation: BossOperation::Control {
                                session_id,
                                action: waku_client::boss::EmployeeControl::StartNow,
                            },
                        },
                    )
                })
                .await;
            let _ = this.update(cx, move |this, cx| {
                this.boss_ui.start_now_pending.remove(&session_id);
                match result {
                    Ok(waku_client::ResponsePayload::Boss {
                        result:
                            BossResult::Summoned {
                                state, admission, ..
                            },
                    }) => {
                        // Apply the settled admission now rather than waiting
                        // on the next Boss snapshot — a still-blocked ticket
                        // reads declined immediately and a dispatching one
                        // drops the card without broadcast lag.
                        if let Some(employee) = this
                            .boss_ui
                            .states
                            .values_mut()
                            .flat_map(|boss_state| boss_state.employees.iter_mut())
                            .find(|employee| employee.session_id == session_id)
                        {
                            employee.state = state.into();
                            if let (Some(ticket), Some(admission)) =
                                (&mut employee.ticket, admission)
                            {
                                ticket.force_start = admission.force_start;
                                ticket.blocked_by = admission.blocked_by;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        this.show_toast(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn mark_employee_viewed_for_session(
        &self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let key = self.boss_ui.states.iter().find_map(|(key, state)| {
            state
                .employees
                .iter()
                .chain(state.retired_employees.iter())
                .find(|employee| {
                    employee.session_id == session_id && employee_attention_is_unread(employee)
                })
                .map(|_| *key)
        });
        let Some(key) = key else {
            return;
        };
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = client.request(
                    Uuid::nil(),
                    Uuid::nil(),
                    waku_client::Command::Boss {
                        operation: BossOperation::MarkEmployeeViewed { session_id },
                    },
                );
            })
            .detach();
    }

    pub(super) fn toggle_employee_attention_action(
        &mut self,
        _: &ToggleEmployeeAttention,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.state.selected_session else {
            return;
        };
        // Only active roster entries can be toggled here. Manually archived
        // employees stay archived; the shortcut is for an idle sidebar row.
        let target = self.boss_ui.states.iter().find_map(|(key, state)| {
            state
                .employees
                .iter()
                .find(|employee| employee.session_id == session_id && employee.expired())
                .map(|employee| (*key, !employee.needs_attention))
        });
        let Some((key, needs_attention)) = target else {
            return;
        };
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = client.request(
                    Uuid::nil(),
                    Uuid::nil(),
                    waku_client::Command::Boss {
                        operation: BossOperation::SetEmployeeAttention {
                            session_id,
                            needs_attention,
                        },
                    },
                );
            })
            .detach();
    }
}

/// An `Open` reply lands on whatever surface the user had when the request
/// went out. If they have since navigated — a project-switcher commit, a
/// sidebar click — the open's intent is stale and the reply must not
/// activate the chat over the surface they chose.
fn boss_open_reply_navigates(open_from: Option<Uuid>, selected: Option<Uuid>) -> bool {
    open_from == selected
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// 1-based admission order among the daemon's queued employees — errands
/// included, so a goal's neutral wait detail accounts for the hidden work
/// ahead of it without revealing a position number.
fn boss_queue_ranks(state: &BossState) -> HashMap<Uuid, usize> {
    let mut queued: Vec<&waku_protocol::boss::BossEmployee> = state
        .employees
        .iter()
        .filter(|employee| employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Queued)
        .collect();
    queued.sort_by(|left, right| left.admission_order(right));
    queued
        .iter()
        .enumerate()
        .map(|(index, employee)| (employee.session_id, index + 1))
        .collect()
}

/// The queue group a ticket's position counts in — the daemon's
/// `queue_root`: walk `supervisor_id` up the employee chain until the
/// parent is not an employee. Subordinates queue under the same root as
/// their supervisor's summon.
fn boss_queue_root(state: &BossState, employee: &BossEmployee) -> Uuid {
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

/// The employee's 1-based position inside its own queue root and the root's
/// queued count — the card's "Position N of M". Mirrors the daemon's
/// `queue_position`: admission order within the group, `None` when the
/// employee is not waiting.
fn boss_queue_position(state: &BossState, session_id: Uuid) -> Option<(usize, usize)> {
    let employee = state
        .employees
        .iter()
        .find(|entry| entry.session_id == session_id)?;
    if employee.lifecycle() != waku_protocol::boss::EmployeeLifecycle::Queued {
        return None;
    }
    let root = boss_queue_root(state, employee);
    employee.ticket.as_ref()?;
    let mut position = 0;
    let mut total = 0;
    for entry in &state.employees {
        if entry.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Queued
            && boss_queue_root(state, entry) == root
        {
            total += 1;
            if entry.admission_order(employee) != std::cmp::Ordering::Greater {
                position += 1;
            }
        }
    }
    (position > 0).then_some((position, total))
}

/// The truthful state the queued card renders — the plan's
/// `Queued → Starting → gone, or back to Queued` cycle. `Waiting` waits on
/// admission; `Starting` carries a committed `startNow` that dispatch has
/// not settled; `Declined` is a committed start the broker still cannot
/// grant — the card re-arms the action rather than pretending success.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QueuedCardPhase {
    Waiting,
    Starting,
    Declined,
}

/// Everything the tail row paints, derived in one place so the renderer
/// stays a stencil. `key` routes the control op to the owning daemon.
pub(super) struct QueuedEmployeeCard {
    pub key: DaemonKey,
    pub session_id: Uuid,
    pub phase: QueuedCardPhase,
    pub headline: String,
    pub secondary: Option<String>,
}

/// The card's phase and copy for a queued ticket — blocker kind chooses
/// the headline; position and slot counts land on the secondary line only
/// when they help the reader act.
fn queued_card_copy(
    employee: &BossEmployee,
    position: Option<(usize, usize)>,
    start_pending: bool,
) -> (QueuedCardPhase, String, Option<String>) {
    use waku_protocol::boss::AdmissionBlocker;
    let ticket = employee.ticket.as_ref();
    let blocker = ticket.and_then(|ticket| {
        ticket
            .blocked_by
            .iter()
            .find(|blocker| !matches!(blocker, AdmissionBlocker::Plan { .. }))
            .or_else(|| ticket.blocked_by.first())
    });
    let reason = || match blocker {
        Some(AdmissionBlocker::ModelLimit { used, limit }) => {
            tr!("boss.queue_card_slots_in_use", used = used, limit = limit)
        }
        Some(
            AdmissionBlocker::HostResources { detail }
            | AdmissionBlocker::OutcomeWait { detail }
            | AdmissionBlocker::EmployeeBase { detail },
        ) => detail.clone(),
        Some(AdmissionBlocker::Plan { error }) => error.detail.clone(),
        None => tr!("boss.goals_queue_admission"),
    };
    let forced = ticket.is_some_and(|ticket| ticket.force_start) || start_pending;
    if forced && blocker.is_some() {
        return (
            QueuedCardPhase::Declined,
            tr!("boss.queue_card_still_waiting", reason = reason()),
            None,
        );
    }
    if forced {
        return (
            QueuedCardPhase::Starting,
            tr!("boss.goals_status_starting"),
            None,
        );
    }
    let position = position
        .filter(|(rank, _)| *rank > 1)
        .map(|(rank, total)| tr!("boss.queue_card_position", position = rank, total = total));
    let (headline, secondary) = match blocker {
        Some(AdmissionBlocker::ModelLimit { used, limit }) => (
            tr!("boss.queue_card_waiting_slot"),
            Some(position.unwrap_or_else(|| {
                tr!("boss.queue_card_slots_in_use", used = used, limit = limit)
            })),
        ),
        Some(AdmissionBlocker::HostResources { .. }) => {
            (tr!("boss.queue_card_waiting_resources"), Some(reason()))
        }
        Some(_) => (tr!("boss.goals_status_queued"), Some(reason())),
        None => (tr!("boss.goals_status_queued"), position),
    };
    (QueuedCardPhase::Waiting, headline, secondary)
}

#[cfg(test)]
mod tests;
