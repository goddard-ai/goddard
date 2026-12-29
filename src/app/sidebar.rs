use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike, Utc};
use gpui::{AvailableSpace, ContentMask, DispatchPhase, KeyBinding, ScrollEvent, Task, actions};

use super::*;
use crate::ui::ActivationExt;
use crate::ui::shortcut::ShortcutHint;
use crate::ui::style::{DesktopStyle, NavigationRow, SidebarRowStyle, TextRole};
use waku_client::friends::TransferStatus;
use waku_client::persistence::SidebarProjectOrderEntry;

actions!(waku_sidebar, [CancelSessionRename, ReleaseSidebarGroupAlt]);

#[derive(Clone)]
struct SidebarProjectDrag {
    entry: SidebarProjectOrderEntry,
    title: SharedString,
}

struct SidebarProjectDragView {
    title: SharedString,
}

impl gpui::Render for SidebarProjectDragView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        div()
            .h(px(24.0))
            .pl(px(6.0))
            .pr(px(10.0))
            .rounded(px(8.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.composer)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(sp(12.5))
            .text_color(theme.text_secondary)
            .child(icon("icons/folder.svg", 11.0, theme.text_tertiary))
            .child(self.title.clone())
    }
}

pub(super) const SESSION_RENAME_PARENT_CONTEXT: &str = "SessionRename";
const SESSION_RENAME_FIELD_CONTEXT: &str = "SessionRename > TextInput";
const SIDEBAR_GROUP_ALT_CONTEXT: &str = "SidebarGroupAlt";

/// Keep Escape inside the focused inline editor so it cancels the rename,
/// rather than falling through to the window-wide Stop action.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            "escape",
            CancelSessionRename,
            Some(SESSION_RENAME_FIELD_CONTEXT),
        ),
        // Workspace's `escape → CancelTurn` outranks element `on_key_down`
        // handlers in this GPUI fork, so the focused Option control needs
        // its own context to see the release key at all.
        KeyBinding::new("escape", ReleaseSidebarGroupAlt, Some(SIDEBAR_GROUP_ALT_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum SessionDateGroup {
    Today,
    Yesterday,
    Last7Days,
    Last30Days,
    ThisYear,
    More,
}

impl SessionDateGroup {
    const ALL: [Self; 6] = [
        Self::Today,
        Self::Yesterday,
        Self::Last7Days,
        Self::Last30Days,
        Self::ThisYear,
        Self::More,
    ];

    fn index(self) -> usize {
        match self {
            Self::Today => 0,
            Self::Yesterday => 1,
            Self::Last7Days => 2,
            Self::Last30Days => 3,
            Self::ThisYear => 4,
            Self::More => 5,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Today => tr!("sidebar.today"),
            Self::Yesterday => tr!("sidebar.yesterday"),
            Self::Last7Days => tr!("sidebar.last_7_days"),
            Self::Last30Days => tr!("sidebar.last_30_days"),
            Self::ThisYear => tr!("sidebar.this_year"),
            Self::More => tr!("sidebar.more"),
        }
    }
}

/// Stable identity for a collapsible sidebar section. Keeping both variants in
/// one set preserves each view's disclosure state when the user switches
/// between Project and Date grouping.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum SidebarGroup {
    /// Rushed tasks, above Pinned in either grouping.
    Rushed,
    /// Pinned tasks that are not rushed.
    Pinned,
    /// Every terminal — session-scoped and global — sitting between the
    /// search field and the session history. Starts collapsed; pinned
    /// terminals and the selected standalone one keep a row while it is.
    Terminals,
    /// Swept and stale tasks, always the last section regardless of
    /// grouping. Starts collapsed like Terminals.
    Dormant,
    Landed,
    /// Boss-published files and folders from the last day, in their own
    /// section directly above the Boss block in either grouping.
    Deliverables,
    Planning,
    /// Building assignments. The old internal/persisted name preserves disclosure state.
    Outcomes,
    Errands,
    Waiting,
    /// Legacy assignments whose purpose has not been explicitly classified.
    Employees,
    Date(SessionDateGroup),
    Project(Uuid),
    Projectless,
}

impl SidebarGroup {
    fn is_employee_group(self) -> bool {
        matches!(
            self,
            Self::Outcomes | Self::Errands | Self::Waiting | Self::Employees
        )
    }

    pub(super) fn element_key(self) -> SharedString {
        match self {
            Self::Rushed => "rushed".into(),
            Self::Pinned => "pinned".into(),
            Self::Terminals => "terminals".into(),
            Self::Dormant => "dormant".into(),
            Self::Landed => "landed".into(),
            Self::Deliverables => "deliverables".into(),
            Self::Planning => "phase-planning".into(),
            Self::Outcomes => "outcomes".into(),
            Self::Errands => "errands".into(),
            Self::Waiting => "waiting".into(),
            Self::Employees => "employees".into(),
            Self::Date(group) => format!("date-{}", group.index()).into(),
            Self::Project(project_id) => format!("project-{project_id}").into(),
            Self::Projectless => "projectless".into(),
        }
    }

    /// The fold set's serialized form — the disclosure state survives a
    /// relaunch through `PersistedState::sidebar_collapsed_groups`.
    pub(super) fn persisted(self) -> PersistedSidebarGroup {
        match self {
            Self::Rushed => PersistedSidebarGroup::Rushed,
            Self::Pinned => PersistedSidebarGroup::Pinned,
            Self::Terminals => PersistedSidebarGroup::Terminals,
            Self::Dormant => PersistedSidebarGroup::Dormant,
            Self::Landed => PersistedSidebarGroup::Landed,
            Self::Deliverables => PersistedSidebarGroup::Deliverables,
            Self::Planning => PersistedSidebarGroup::Planning,
            Self::Outcomes => PersistedSidebarGroup::Outcomes,
            Self::Errands => PersistedSidebarGroup::Errands,
            Self::Waiting => PersistedSidebarGroup::Waiting,
            Self::Employees => PersistedSidebarGroup::Employees,
            Self::Date(group) => PersistedSidebarGroup::Date(group.index()),
            Self::Project(project_id) => PersistedSidebarGroup::Project(project_id),
            Self::Projectless => PersistedSidebarGroup::Projectless,
        }
    }

    /// A stored fold back to its group. `Date` resolves through
    /// `SessionDateGroup::ALL`, so an index from a newer build drops rather
    /// than dangles.
    pub(super) fn from_persisted(group: PersistedSidebarGroup) -> Option<Self> {
        Some(match group {
            PersistedSidebarGroup::Rushed => Self::Rushed,
            PersistedSidebarGroup::Pinned => Self::Pinned,
            PersistedSidebarGroup::Terminals => Self::Terminals,
            PersistedSidebarGroup::Dormant => Self::Dormant,
            PersistedSidebarGroup::Landed => Self::Landed,
            PersistedSidebarGroup::Deliverables => Self::Deliverables,
            PersistedSidebarGroup::Planning => Self::Planning,
            PersistedSidebarGroup::Outcomes => Self::Outcomes,
            PersistedSidebarGroup::Errands => Self::Errands,
            PersistedSidebarGroup::Waiting => Self::Waiting,
            PersistedSidebarGroup::Employees => Self::Employees,
            PersistedSidebarGroup::Date(index) => Self::Date(*SessionDateGroup::ALL.get(index)?),
            PersistedSidebarGroup::Project(project_id) => Self::Project(project_id),
            PersistedSidebarGroup::Projectless => Self::Projectless,
        })
    }

    fn mix_fingerprint(self, fingerprint: u64) -> u64 {
        match self {
            Self::Rushed => mix(fingerprint, 0x800),
            Self::Pinned => mix(fingerprint, 0x300),
            Self::Terminals => mix(fingerprint, 0x400),
            Self::Dormant => mix(fingerprint, 0x500),
            Self::Landed => mix(fingerprint, 0x900),
            Self::Deliverables => mix(fingerprint, 0x700),
            Self::Planning => mix(fingerprint, 0x601),
            Self::Errands => mix(fingerprint, 0x602),
            Self::Outcomes => mix(fingerprint, 0x603),
            Self::Employees => mix(fingerprint, 0x604),
            Self::Waiting => mix(fingerprint, 0x605),
            Self::Date(group) => mix(fingerprint, group.index() as u64 + 1),
            Self::Project(project_id) => mix_uuid(mix(fingerprint, 0x100), project_id),
            Self::Projectless => mix(fingerprint, 0x200),
        }
    }
}

/// Which group headers carry the group-local Option control: the boss's
/// employee sections and every date/project session group. Pinned, Dormant,
/// Terminals, Deliverables, and Planning headers keep only the fold click —
/// pinned and dormant rows still answer to a physical Option hold.
fn sidebar_group_has_alt_toggle(group: SidebarGroup) -> bool {
    matches!(
        group,
        SidebarGroup::Outcomes
            | SidebarGroup::Errands
            | SidebarGroup::Waiting
            | SidebarGroup::Employees
            | SidebarGroup::Date(_)
            | SidebarGroup::Project(_)
            | SidebarGroup::Projectless
    )
}

/// An engaged group-local Option header. Employee sections repeat once per
/// boss, so the engaging header's row index — not its `SidebarGroup` — is
/// the identity; the group is kept alongside to validate the index against
/// a rebuilt snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SidebarGroupAlt {
    /// Index of the engaging `SidebarRow::Header` in the current rows
    /// snapshot.
    pub(super) row: usize,
    /// The group that header rendered.
    pub(super) group: SidebarGroup,
    /// The Boss host whose section owns the header — employee groups repeat
    /// once per host, so `row` and `group` alone cannot tell a rebuild's
    /// identical-named section apart from the one that armed.
    pub(super) boss: Option<waku_client::DaemonKey>,
    /// Keyboard engagement survives the pointer leaving the group; a mouse
    /// click engagement ends at the group's edge.
    pub(super) sticky: bool,
}

/// Whether a stored engagement still heads the group it armed on. Rows
/// rebuild on every structural sidebar change, so the index alone is not
/// proof — the row it lands on must still be that group's header.
fn sidebar_group_alt_active(rows: &[SidebarRow], engaged: SidebarGroupAlt) -> bool {
    if rows.get(engaged.row) != Some(&SidebarRow::Header(engaged.group)) {
        return false;
    }
    sidebar_group_alt_boss(rows, engaged.row, engaged.group) == engaged.boss
}

/// The Boss host whose block owns an employee-section header — the nearest
/// `SidebarRow::Boss` above it. Session-side groups never sit in a boss
/// block and return `None`.
fn sidebar_group_alt_boss(
    rows: &[SidebarRow],
    index: usize,
    group: SidebarGroup,
) -> Option<waku_client::DaemonKey> {
    if !matches!(
        group,
        SidebarGroup::Outcomes
            | SidebarGroup::Errands
            | SidebarGroup::Waiting
            | SidebarGroup::Employees
            | SidebarGroup::Planning
    ) {
        return None;
    }
    rows.get(..index)?.iter().rev().find_map(|row| match row {
        SidebarRow::Boss(key) => Some(*key),
        _ => None,
    })
}

fn sidebar_purpose_group(
    purpose: Option<waku_protocol::boss::EmployeePurpose>,
    queued: bool,
) -> SidebarGroup {
    if queued {
        return SidebarGroup::Waiting;
    }
    match purpose {
        Some(waku_protocol::boss::EmployeePurpose::Building) => SidebarGroup::Outcomes,
        Some(waku_protocol::boss::EmployeePurpose::Helping) => SidebarGroup::Errands,
        None => SidebarGroup::Employees,
    }
}

fn sidebar_grouping_label(grouping: SidebarGrouping) -> String {
    match grouping {
        SidebarGrouping::Project => tr!("sidebar.grouping_project"),
        SidebarGrouping::Date => tr!("sidebar.grouping_date"),
    }
}

fn sidebar_ordering_label(ordering: SidebarOrdering) -> String {
    match ordering {
        SidebarOrdering::LastUpdated => tr!("sidebar.ordering_last_updated"),
        SidebarOrdering::LastCreated => tr!("sidebar.ordering_last_created"),
    }
}

fn sidebar_project_ordering_label(ordering: SidebarProjectOrdering) -> String {
    match ordering {
        SidebarProjectOrdering::Recent => tr!("sidebar.project_order_recent"),
        SidebarProjectOrdering::Manual => tr!("sidebar.project_order_manual"),
    }
}

/// Calendar days for Today/Yesterday, followed by elapsed ages for older groups.
#[derive(Clone, Copy)]
struct SidebarDateContext {
    now: u64,
    today: NaiveDate,
    calendar_year: i32,
    day_start_hour: u32,
}

impl SidebarDateContext {
    fn new(now: DateTime<Local>, day_start_hour: u32) -> Self {
        let day_start_hour = day_start_hour.min(6);
        Self {
            now: now.timestamp().max(0) as u64,
            today: sidebar_work_date(&now, day_start_hour),
            calendar_year: now.year(),
            day_start_hour,
        }
    }
}

fn sidebar_work_date(local: &DateTime<Local>, day_start_hour: u32) -> NaiveDate {
    let date = local.date_naive();
    if local.hour() < day_start_hour {
        date.pred_opt().unwrap_or(date)
    } else {
        date
    }
}

/// The first occurrence of an ambiguous hour wins; a skipped hour starts at
/// the first valid local minute after it, matching the browser's Date behavior.
pub(super) fn next_sidebar_day_start(now: u64, day_start_hour: u32) -> Option<u64> {
    let local = DateTime::<Utc>::from_timestamp(i64::try_from(now).ok()?, 0)?.with_timezone(&Local);
    let date = sidebar_work_date(&local, day_start_hour.min(6)).succ_opt()?;
    let start = date.and_hms_opt(day_start_hour.min(6), 0, 0)?;
    (0..=180).find_map(|minute| {
        let local = start.checked_add_signed(chrono::Duration::minutes(minute))?;
        let boundary = Local.from_local_datetime(&local).earliest()?;
        u64::try_from(boundary.timestamp())
            .ok()
            .filter(|at| *at > now)
    })
}

fn session_date_group(timestamp: u64, dates: SidebarDateContext) -> SessionDateGroup {
    let Some(local) = i64::try_from(timestamp)
        .ok()
        .and_then(|timestamp| DateTime::<Utc>::from_timestamp(timestamp, 0))
        .map(|timestamp| timestamp.with_timezone(&Local))
    else {
        return SessionDateGroup::Today;
    };
    let date = sidebar_work_date(&local, dates.day_start_hour);
    if date >= dates.today {
        return SessionDateGroup::Today;
    }
    if Some(date) == dates.today.pred_opt() {
        return SessionDateGroup::Yesterday;
    }
    match dates.now.saturating_sub(timestamp) / 86_400 {
        0..=6 => SessionDateGroup::Last7Days,
        7..=29 => SessionDateGroup::Last30Days,
        _ if local.year() == dates.calendar_year => SessionDateGroup::ThisYear,
        _ => SessionDateGroup::More,
    }
}

#[track_caller]
pub(super) fn session_group_header(theme: &Theme, height: f32) -> Div {
    div()
        .h(px(height))
        .px(px(SIDEBAR_ROW_PADDING))
        .flex()
        .items_center()
        .ui_text(TextRole::Section)
        .text_color(theme.text_secondary)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarGroupHeaderStatus {
    None,
    Queued,
    Working,
    Unread,
}

fn sidebar_group_header_status(
    has_unread: bool,
    has_working: bool,
    queued_count: usize,
) -> SidebarGroupHeaderStatus {
    if has_unread {
        SidebarGroupHeaderStatus::Unread
    } else if has_working {
        SidebarGroupHeaderStatus::Working
    } else if queued_count > 0 {
        SidebarGroupHeaderStatus::Queued
    } else {
        SidebarGroupHeaderStatus::None
    }
}

#[derive(Default)]
pub(super) struct SidebarEmployeeFolds {
    expired_groups: HashSet<SidebarGroup>,
    collapsed: HashSet<SidebarGroup>,
}

impl SidebarEmployeeFolds {
    fn refresh(&mut self, employees: impl IntoIterator<Item = (SidebarGroup, bool)>) {
        let mut groups = HashMap::new();
        for (group, expired) in employees {
            groups
                .entry(group)
                .and_modify(|all_expired| *all_expired &= expired)
                .or_insert(expired);
        }
        let expired_groups: HashSet<_> = groups
            .into_iter()
            .filter_map(|(group, expired)| expired.then_some(group))
            .collect();
        self.collapsed
            .retain(|group| expired_groups.contains(group));
        // Fold only on entry into the all-expired state, so a deliberate
        // expansion stays open until the group has live employees again.
        self.collapsed
            .extend(expired_groups.difference(&self.expired_groups).copied());
        self.expired_groups = expired_groups;
    }

    fn is_collapsed(&self, group: SidebarGroup, manual: &HashSet<SidebarGroup>) -> bool {
        manual.contains(&group) || self.collapsed.contains(&group)
    }
}

/// One boss-employee section — Building, Helping, Waiting, or Employees — nested under its boss
/// row: the header, the working members, then the finished tail capped by a
/// "name finished ago" fold row. A collapsed group renders just its header —
/// the header aggregates its hidden members' unread, queued, and working
/// state, and
/// the at-least-one-member rule only applies to an expanded group.
fn append_sidebar_employee_group(
    rows: &mut Vec<SidebarRow>,
    group: SidebarGroup,
    key: waku_client::DaemonKey,
    active: &[Uuid],
    idle: &[Uuid],
    collapsed: bool,
    idle_visible: usize,
) {
    if active.is_empty() && idle.is_empty() {
        return;
    }
    rows.push(SidebarRow::Header(group));
    if !collapsed {
        rows.extend(active.iter().copied().map(SidebarRow::Employee));
        // The fold never swallows the whole section: with no working
        // member to hold a row, the freshest finished one stays out.
        let shown = sidebar_employee_idle_shown(idle_visible, active.is_empty());
        rows.extend(idle.iter().take(shown).copied().map(SidebarRow::Employee));
        if idle.len() > shown {
            rows.push(match group {
                SidebarGroup::Errands => SidebarRow::ErrandsShowMore(key),
                SidebarGroup::Employees => SidebarRow::EmployeesShowMore(key),
                _ => SidebarRow::BossShowMore(key),
            });
        }
    }
}

/// How many finished employees an expanded group lists before its fold row:
/// the user's revealed count, bottoming out at one when the group has no
/// working member to keep it non-empty.
fn sidebar_employee_idle_shown(idle_visible: usize, no_active: bool) -> usize {
    idle_visible.max(usize::from(no_active))
}

/// The boss's draft planning sessions — its own work rather than delegated
/// tasks, nested under the boss row ahead of the employee sections. Every
/// draft lists while the group is expanded: there is no working/idle split
/// and no fold row. A collapsed group keeps only its header, which
/// aggregates the hidden sessions' unread and working state.
fn append_sidebar_planning_group(rows: &mut Vec<SidebarRow>, sessions: &[Uuid], collapsed: bool) {
    if sessions.is_empty() {
        return;
    }
    rows.push(SidebarRow::Header(SidebarGroup::Planning));
    if !collapsed {
        rows.extend(sessions.iter().copied().map(SidebarRow::Planning));
    }
}

/// Flat Boss lists keep planning first and expose every listed employee,
/// independent of any remembered group folds or per-group reveal counts.
fn append_sidebar_ungrouped_roster(
    rows: &mut Vec<SidebarRow>,
    planning: &[Uuid],
    employees: impl Iterator<Item = Uuid>,
) {
    rows.extend(planning.iter().copied().map(SidebarRow::Planning));
    rows.extend(employees.map(SidebarRow::Employee));
}

/// The member faces a collapsed employee group's header previews — up to
/// `SIDEBAR_COLLAPSED_GROUP_AVATARS` members with a resolvable identity —
/// and the member count its "+N more" tail omits. A member without an
/// identity can't paint a face, so it falls into the omitted count.
fn collapsed_employee_avatar_strip<'a>(
    members: &[Uuid],
    identities: &'a HashMap<Uuid, waku_client::boss::BossIdentity>,
    expired: &HashSet<Uuid>,
) -> (Vec<(&'a waku_client::boss::BossIdentity, bool)>, usize) {
    let mut faces = Vec::new();
    let mut omitted = 0;
    for id in members {
        if faces.len() < SIDEBAR_COLLAPSED_GROUP_AVATARS
            && let Some(identity) = identities.get(id)
        {
            faces.push((identity, expired.contains(id)));
        } else {
            omitted += 1;
        }
    }
    (faces, omitted)
}

/// One row's answer at the avatar gate — paint now, or keep waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarEmployeeAvatarGate {
    /// The row may paint: its raster is cached, its wait lapsed, or it
    /// has painted once already.
    Ready,
    /// The row holds out of the snapshot while its raster renders.
    /// `fresh` marks a wait this call just armed — the caller edges the
    /// event pump for it since a dedup-marked render request would
    /// signal nothing.
    Waiting { fresh: bool },
}

/// The pure half of the sidebar employee avatar gate: whether a row may
/// paint given its raster cache state. A missing raster arms a
/// `SIDEBAR_EMPLOYEE_AVATAR_WAIT` deadline and withholds the row; the
/// raster landing reveals it early and a lapsed deadline reveals it on
/// the letter fallback, so no render outcome can hide it for good. A
/// revealed row stays revealed — a later cache eviction never re-hides
/// it.
fn sidebar_employee_avatar_gate(
    waits: &mut HashMap<Uuid, Instant>,
    released: &mut HashSet<Uuid>,
    id: Uuid,
    cached: bool,
    now: Instant,
) -> SidebarEmployeeAvatarGate {
    if released.contains(&id) {
        return SidebarEmployeeAvatarGate::Ready;
    }
    if cached {
        waits.remove(&id);
        released.insert(id);
        return SidebarEmployeeAvatarGate::Ready;
    }
    match waits.get(&id) {
        Some(deadline) if *deadline <= now => {
            waits.remove(&id);
            released.insert(id);
            SidebarEmployeeAvatarGate::Ready
        }
        Some(_) => SidebarEmployeeAvatarGate::Waiting { fresh: false },
        None => {
            waits.insert(id, now + SIDEBAR_EMPLOYEE_AVATAR_WAIT);
            SidebarEmployeeAvatarGate::Waiting { fresh: true }
        }
    }
}

/// Live roster entries override dismissals from their previous admission,
/// including while queued and before the unarchived session snapshot arrives.
/// Expired employees still honor the user's archive choices.
fn sidebar_employee_shown(
    id: &Uuid,
    sessions: &[AgentSession],
    dismissed: &std::collections::BTreeSet<Uuid>,
    live: bool,
) -> bool {
    live || (!dismissed.contains(id)
        && sessions
            .iter()
            .find(|session| session.id == *id)
            .is_none_or(|session| session.archived_at.is_none()))
}

fn append_sidebar_group_rows(
    rows: &mut Vec<SidebarRow>,
    group: SidebarGroup,
    sessions: &[Uuid],
    collapsed: bool,
    fold: Option<SidebarFold>,
) {
    if sessions.is_empty() && fold.is_none() {
        return;
    }

    rows.push(SidebarRow::Header(group));
    if !collapsed {
        rows.extend(sessions.iter().copied().map(SidebarRow::Session));
        rows.extend(fold.map(|fold| fold.row(group)));
    }
    rows.push(SidebarRow::CollapsibleGroupSpacer { collapsed });
}

/// The published deliverables the sidebar lists, split like a project group's
/// sessions: live rows first, then the dormant tail a "Show dormant" row
/// reveals. A live deliverable keeps its row for twenty-four hours after its last
/// publish — an older one ages out of the sidebar entirely rather than
/// falling into a date or project group. Pinned and dormant deliverables are
/// user-managed state and never age out; a pin outranks a sweep the way a
/// pinned task cannot be dormant; archived deliverables leave the list entirely.
/// A plan document's snapshot stays inside its planning flow instead — the
/// daemon tags it `plan_id`, and it never lists here at all.
fn sidebar_recent_deliverables(
    states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    now: u64,
) -> (
    Vec<(waku_client::DaemonKey, Uuid)>,
    Vec<(waku_client::DaemonKey, Uuid)>,
) {
    let mut live = Vec::new();
    let mut dormant = Vec::new();
    for (key, deliverable) in states.iter().flat_map(|(key, state)| {
        state
            .deliverables
            .iter()
            .map(move |deliverable| (*key, deliverable))
    }) {
        if deliverable.archived_at.is_some() || deliverable.plan_id.is_some() {
            continue;
        }
        let pinned = deliverable.pinned_at.is_some();
        if !pinned && deliverable.dormant_at.is_some() {
            dormant.push((key, deliverable));
        } else if pinned
            || now.saturating_sub(deliverable.updated_at) < SIDEBAR_DELIVERABLE_RECENT_SECS
        {
            live.push((key, deliverable));
        }
    }
    // Hosts come out of a HashMap, so ties need a stable key or the order
    // would churn with every rebuild. Pinned rows lead the live list the
    // way pinned tasks lead the sidebar.
    let order =
        |(key, deliverable): &(waku_client::DaemonKey, &waku_client::boss::BossDeliverable)| {
            (
                std::cmp::Reverse(deliverable.updated_at),
                *key,
                deliverable.id,
            )
        };
    live.sort_by(|a, b| {
        b.1.pinned_at
            .is_some()
            .cmp(&a.1.pinned_at.is_some())
            .then(order(a).cmp(&order(b)))
    });
    dormant.sort_by(|a, b| order(a).cmp(&order(b)));
    (
        live.into_iter()
            .map(|(key, deliverable)| (key, deliverable.id))
            .collect(),
        dormant
            .into_iter()
            .map(|(key, deliverable)| (key, deliverable.id))
            .collect(),
    )
}

fn sidebar_deliverables_have_unread(
    states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    live: &[(waku_client::DaemonKey, Uuid)],
    dormant: &[(waku_client::DaemonKey, Uuid)],
) -> bool {
    live.iter().chain(dormant).any(|(key, id)| {
        states
            .get(key)
            .and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == *id)
            })
            .is_some_and(|deliverable| {
                deliverable
                    .viewed_at
                    .is_none_or(|viewed| viewed < deliverable.updated_at)
            })
    })
}

fn updater_button_available_content(
    foreground: Hsla,
    label: SharedString,
    label_reveal: f32,
) -> Div {
    div()
        .relative()
        .size_full()
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(1.0 - label_reveal)
                .child(icon("icons/download.svg", 12.0, foreground)),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .opacity(label_reveal)
                .child(label),
        )
}

pub(super) const SIDEBAR_SESSION_ROW_GAP: f32 = NavigationRow::STANDARD.after;
const SIDEBAR_ROSTER_HEADER_HEIGHT: f32 = 26.;
const SIDEBAR_ROSTER_HEADER_TOP_GAP: f32 = 3.5;
const SIDEBAR_ACTION_ROW_HEIGHT: f32 = 30.0;
/// Separation above each action button in the sidebar stack. Kept inside the
/// list row — like the session row gap — so measured and estimated heights
/// stay identical.
const SIDEBAR_ACTION_ROW_GAP: f32 = 2.0;
const SIDEBAR_GROUP_HEADER_HEIGHT: f32 = 28.0;
const SIDEBAR_GROUP_HEADER_BOTTOM_GAP: f32 = 2.0;
const SIDEBAR_SHOW_MORE_ROW_HEIGHT: f32 = 30.0;
/// The larger separation used after expanded groups and between sidebar blocks.
const SIDEBAR_GROUP_SPACER_HEIGHT: f32 = 11.0;

/// How long a published deliverable keeps its row in the Recent deliverables group —
/// measured from its last publish, so a re-published deliverable jumps back in.
const SIDEBAR_DELIVERABLE_RECENT_SECS: u64 = 24 * 60 * 60;
/// Live deliverables shown before the rest fold behind "Show more" — a
/// tighter cap than a project group's since the section is a jump rail, not
/// a list to browse. Pinned rows lead and count toward the cap.
const SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE: usize = 5;
const SIDEBAR_ROW_GUTTER: f32 = 8.0;
// Move the row edges outward while keeping their contents in the same columns.
pub(super) const SIDEBAR_ROW_HIGHLIGHT_OUTSET: f32 = 2.0;
pub(super) const SIDEBAR_ROW_PADDING: f32 = 8.0 + SIDEBAR_ROW_HIGHLIGHT_OUTSET;

/// Shared geometry for task buttons in the sidebar and Boss Tasks.
#[track_caller]
pub(super) fn task_row_frame(id: SharedString, height: Pixels) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w_full()
        .min_w_0()
        .px(px(SIDEBAR_ROW_PADDING))
        .h(height)
        .py(px(NavigationRow::STANDARD.inset))
        .rounded(px(9.0))
        .cursor_default()
}

/// Keep the gap outside the hit area but inside the virtual list's measured item.
#[track_caller]
pub(super) fn task_list_item(row: impl IntoElement) -> Div {
    div()
        .relative()
        .w_full()
        .pb(px(SIDEBAR_SESSION_ROW_GAP))
        .child(row)
}

#[track_caller]
pub(super) fn task_row_title(theme: &Theme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .line_clamp(1)
        .text_overflow(gpui::TextOverflow::Truncate("...".into()))
        .ui_text(TextRole::RowTitle)
        .text_color(theme.text)
}

#[track_caller]
pub(super) fn task_row_detail() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .min_h(sp(15.0))
        .ui_text(TextRole::Detail)
}

const BOSS_SIDEBAR_ROW_GAP: f32 = NavigationRow::AVATAR_GAP;
const SIDEBAR_GROUP_ICON_WIDTH: f32 = 14.0;
const SIDEBAR_GROUP_ICON_GAP: f32 = 5.0;
/// A grouped row indents just far enough to align its title's first glyph
/// with the group label's: header inset + icon width + icon-to-label gap.
pub(super) const SIDEBAR_GROUP_CHILD_PADDING: f32 =
    SIDEBAR_ROW_PADDING + SIDEBAR_GROUP_ICON_WIDTH + SIDEBAR_GROUP_ICON_GAP;
/// How long a new employee's row waits for its avatar raster before
/// showing anyway — long enough to cover a queued render, short enough
/// that a failed or starved job cannot hide the row for long.
const SIDEBAR_EMPLOYEE_AVATAR_WAIT: Duration = Duration::from_secs(1);
/// Member faces a collapsed employee group's header previews before its
/// "+N more" tail counts the rest.
const SIDEBAR_COLLAPSED_GROUP_AVATARS: usize = 4;
/// Collapsed groups preview member faces at 16px on their own line.
const SIDEBAR_COLLAPSED_GROUP_AVATAR_SIZE: f32 = 16.0;
/// Chats shown under a project group before the rest fold behind "Show more".
const SIDEBAR_PROJECT_DEFAULT_VISIBLE: usize = 16;
const SIDEBAR_PROJECT_REVEAL_BATCH: usize = 30;
/// How long the primary modifier must stay down before the sidebar reveals
/// its ⌘1–⌘9 chips — long enough that quicker chords never flash them.
pub(super) const SIDEBAR_SHORTCUT_HOLD_DELAY: Duration = Duration::from_millis(400);
const SIDEBAR_ALT_PEEK_DELAY: Duration = Duration::from_millis(300);
/// Number of sidebar tasks reachable by the ⌘1–⌘9 row shortcuts.
const SIDEBAR_SHORTCUT_TARGET_COUNT: usize = 9;
/// Width of the gradient that dissolves row content ahead of a ⌘n chip.
const SIDEBAR_SHORTCUT_CHIP_FADE_WIDTH: f32 = 28.0;

/// Resting diameter of a dock button.
const DOCK_ITEM_REST: f32 = 66.0;
/// Magnified diameter — the largest a button reaches under the pointer.
const DOCK_ITEM_PEAK: f32 = 90.0;
/// Horizontal reach of the magnification bump, in px from the pointer.
const DOCK_MAGNIFY_RADIUS: f32 = 90.0;
/// The row's leading inset from the sidebar edge, and its button spacing.
const DOCK_LEFT_INSET: f32 = 4.5;
const DOCK_ITEM_GAP: f32 = 2.0;
/// The dock's resting bottom inset — the Sketch placement.
const DOCK_BOTTOM_INSET: f32 = 3.5;
/// How far below its resting spot the dock parks while hidden: enough to
/// drop its top edge under the window's bottom edge at peak diameter —
/// 90 circle + 20.5 label slot + the 3.5 inset, rounded up.
const DOCK_HIDDEN_DEPTH: f32 = 120.0;
/// Rise on hover; the drop is quicker so the dock clears promptly.
const DOCK_RISE: Duration = Duration::from_millis(180);
const DOCK_DROP: Duration = Duration::from_millis(140);
/// The footer bar's visible height. The dock's hover trigger runs a
/// quarter taller, reaching into the list above without changing the bar.
const SIDEBAR_FOOTER_HEIGHT: f32 = 40.0;
const DOCK_TRIGGER_HEIGHT: f32 = SIDEBAR_FOOTER_HEIGHT * 1.25;
/// The hover-label slot above each button.
const DOCK_LABEL_HEIGHT: f32 = 20.5;
/// The strip the risen dock owns along the window's bottom-left — label
/// slot, peak diameter, resting inset — for hit-testing the pointer
/// against it from outside its element tree.
const DOCK_STRIP_HEIGHT: f32 = DOCK_LABEL_HEIGHT + DOCK_ITEM_PEAK + DOCK_BOTTOM_INSET;

/// Sketch "Dock Indicator": the resting hint the footer shows while the
/// quick-action dock is enabled — a cluster of mini orbs standing in for
/// the settings and keybinding buttons the risen dock replaces. Its box
/// in the footer, measured from the footer's left content edge.
const DOCK_IND_LEFT: f32 = 1.78;
const DOCK_IND_TOP: f32 = 6.78;
const DOCK_IND_WIDTH: f32 = 45.86;
const DOCK_IND_HEIGHT: f32 = 27.72;
/// Each orb's theme circle is a 22.68px disc — (x, y) of its top-left in
/// indicator space. The right one sits left of its tile's frame origin:
/// the Sketch tile is rotated +10° about its center, and the circle is
/// off-center inside it.
const DOCK_IND_ORB: f32 = 22.68;
const DOCK_IND_CIRCLES: [(f32, f32); 3] = [(2.016, 3.024), (12.096, 0.252), (21.168, 2.016)];
/// The exported orb webps per tile: (path, canvas, x, y). The canvases
/// are bigger than the orb — baked padding around the gradient art — so
/// each image is anchored by the offset that lands its painted disc on
/// the circle rather than inset_0.
const DOCK_IND_ORBS: [(&str, f32, f32, f32); 3] = [
    ("images/dock-ind-orb-left.webp", 30.0, -1.644, -0.466),
    ("images/dock-ind-orb-mid.webp", 27.0, 10.436, -1.908),
    ("images/dock-ind-orb-right.webp", 30.0, 17.508, -1.474),
];
/// The exported glyph sheets per tile: (path, w, h, x, y) — their
/// canvases keep the authored drop shadows and the ±10° tile rotations
/// baked into the svg transforms.
const DOCK_IND_GLYPHS: [(&str, f32, f32, f32, f32); 3] = [
    ("icons/dock-ind-glyph-left.svg", 27.0, 27.0, 0.219, 1.219),
    ("icons/dock-ind-glyph-mid.svg", 24.0, 23.0, 11.219, 0.219),
    ("icons/dock-ind-glyph-right.svg", 27.0, 27.0, 19.219, 0.219),
];

/// The `fill=` a dock glyph sheet gets recolored with — `theme.text`
/// quantized to the bytes the render actually writes. The prewarm memoizes
/// on it, so the string is shared with `dock_glyph_image` rather than
/// recomputed independently.
fn dock_glyph_fill(color: Hsla) -> String {
    let rgb = color.to_rgb();
    format!(
        "fill=\"#{:02x}{:02x}{:02x}\"",
        (rgb.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// A dock glyph recolored to the theme's body text. The source SVGs draw the
/// mark twice — a blurred drop shadow under the solid fill — so the glyph's
/// `fill` is rewritten and the result rendered as an `img()` to keep those
/// authored layers. The image id is a content hash, so repeated renders hit
/// the asset cache.
fn dock_glyph_image(path: &'static str, color: Hsla, cx: &App) -> Option<Arc<gpui::Image>> {
    let bytes = cx.asset_source().load(path).ok()??;
    let fill = dock_glyph_fill(color);
    let source = String::from_utf8_lossy(&bytes)
        .replace("fill=\"black\"", &fill)
        .replace("fill=\"#000000\"", &fill);
    Some(Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::SVG,
        source.into_bytes(),
    )))
}

/// The session row's trailing time: how long ago the agent last replied,
/// shown through a live turn too — or, while `absolute_date` is set (an
/// Option hold or a group-local Option engagement), the reply's calendar
/// date instead. A session that has never replied shows nothing.
pub(super) fn session_time_label(
    session: &AgentSession,
    now: u64,
    absolute_date: bool,
) -> Option<String> {
    if session.status == SessionStatus::Background {
        return Some(tr!("sidebar.status_background"));
    }
    session.last_reply_at.map(|last_reply_at| {
        if absolute_date {
            sidebar_short_date(last_reply_at, now)
        } else {
            format_time_ago(now.saturating_sub(last_reply_at))
        }
    })
}

/// The absolute counterpart to `format_time_ago`: an abbreviated local
/// month and day for the current calendar year ("Oct 25"), the year tacked
/// on for earlier ones ("Oct 25, 2025").
pub(super) fn sidebar_short_date(timestamp: u64, now: u64) -> String {
    let to_local = |at: u64| {
        i64::try_from(at)
            .ok()
            .and_then(|at| DateTime::<Utc>::from_timestamp(at, 0))
            .map(|at| at.with_timezone(&Local))
    };
    let Some(local) = to_local(timestamp) else {
        return String::new();
    };
    if to_local(now).is_some_and(|now| now.year() == local.year()) {
        local.format("%b %-d").to_string()
    } else {
        local.format("%b %-d, %Y").to_string()
    }
}

/// The session row's draft line: the unsent composer text left on the task,
/// flattened to a single line so the row can carry as much of it as the
/// width allows before truncating. `None` when the task holds no draft text
/// — attachments and annotations alone draw no line.
pub(super) fn sidebar_draft_preview(
    drafts: &ComposerDrafts,
    session: &AgentSession,
) -> Option<SharedString> {
    let preview = drafts
        .get_for(session)?
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!preview.is_empty()).then(|| SharedString::from(preview))
}

/// Recency for sidebar ordering and date groups. A submitted turn promotes the
/// task immediately, while metadata edits such as a rename do not; a task with
/// no turns stays anchored to when it was created.
pub(super) fn sidebar_session_timestamp(session: &AgentSession) -> u64 {
    session.last_reply_at.unwrap_or(session.created_at)
}

fn sidebar_landed_recency(session: &AgentSession) -> Option<u64> {
    if session.status != SessionStatus::Idle {
        return None;
    }
    session.last_work_landed_at_ms()
}

/// The dormancy threshold as seconds; `None` — the "Never" setting —
/// disables auto-dormancy entirely.
pub(super) fn dormant_threshold_secs(days: Option<u32>) -> Option<u64> {
    days.map(|days| u64::from(days) * 86_400)
}

/// Whether a session belongs in the sidebar's Dormant group. Two paths land
/// there: an explicit sweep, which stays dormant until any later mutation
/// (`updated_at` overtaking `dormant_at`) wakes it, and staleness — no reply
/// within the configured threshold. Pinned and busy sessions never
/// auto-dormant, and a manual restore snoozes the stale rule until
/// `dormant_exempt_until`.
pub(super) fn session_dormant(
    session: &AgentSession,
    now: u64,
    threshold_secs: Option<u64>,
) -> bool {
    if session
        .dormant_at
        .is_some_and(|swept| swept >= session.updated_at)
    {
        return true;
    }
    let Some(threshold) = threshold_secs else {
        return false;
    };
    if session.pinned_at.is_some()
        || session.is_busy()
        || session
            .dormant_exempt_until
            .is_some_and(|until| until > now)
    {
        return false;
    }
    now.saturating_sub(sidebar_session_timestamp(session)) >= threshold
}

const SIDEBAR_OLDER_TASKS_AGE: u64 = 24 * 60 * 60;
const SIDEBAR_OLDER_TASKS_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const SIDEBAR_DORMANT_MIN_VISIBLE: usize = 20;
const SIDEBAR_PINNED_MIN_VISIBLE: usize = 5;

#[derive(Default)]
pub(super) struct SidebarOlderTasks {
    expanded: HashSet<SidebarGroup>,
    last_input: Option<Rc<Cell<Instant>>>,
    idle_task: Option<Task<()>>,
}

impl SidebarOlderTasks {
    fn reset(&mut self, group: SidebarGroup) -> bool {
        let changed = self.expanded.remove(&group);
        if self.expanded.is_empty() {
            self.idle_task = None;
            self.last_input = None;
        }
        changed
    }
}

/// The ordering preference's sort key. Date grouping uses its own placement
/// rules in `date_sidebar_groups`.
fn sidebar_ordering_timestamp(session: &AgentSession, ordering: SidebarOrdering) -> u64 {
    match ordering {
        SidebarOrdering::LastUpdated => sidebar_session_timestamp(session),
        SidebarOrdering::LastCreated => session.created_at,
    }
}

fn sidebar_older_task_boundary(session: &AgentSession, ordering: SidebarOrdering) -> u64 {
    sidebar_ordering_timestamp(session, ordering).saturating_add(SIDEBAR_OLDER_TASKS_AGE)
}

fn sidebar_landed_older_task_boundary(recency_ms: u64) -> u64 {
    recency_ms
        .div_ceil(1_000)
        .saturating_add(SIDEBAR_OLDER_TASKS_AGE)
}

fn sidebar_older_task_rows(
    sessions: &[&AgentSession],
    boundary: impl Fn(&AgentSession) -> u64,
    now: u64,
    expanded: bool,
    min_visible: usize,
    keep_visible: impl Fn(Uuid) -> bool,
) -> (Vec<Uuid>, Option<SidebarFold>) {
    // Pinned tasks are displayed in activity order even when the age cutoff
    // uses creation time, so tasks that always show may be interspersed.
    let always_visible = |session: &AgentSession| {
        session.is_busy() || boundary(session) > now
    };
    let mut older_slots = if expanded {
        0
    } else {
        let always_visible_count = sessions
            .iter()
            .filter(|session| always_visible(session))
            .count();
        min_visible.saturating_sub(always_visible_count)
    };
    let visible = sessions
        .iter()
        .filter(|session| {
            if expanded || always_visible(session) {
                return true;
            }
            let include = older_slots > 0;
            older_slots = older_slots.saturating_sub(1);
            // Preserve the usual preview before adding older attention rows.
            include || keep_visible(session.id)
        })
        .map(|session| session.id)
        .collect::<Vec<_>>();
    let hidden = sessions.len() - visible.len();
    (
        visible,
        (hidden > 0).then_some(SidebarFold::OlderTasks(hidden)),
    )
}

fn sort_sidebar_sessions(sessions: &mut Vec<&AgentSession>, ordering: SidebarOrdering) {
    sessions
        .sort_by_key(|session| std::cmp::Reverse(sidebar_ordering_timestamp(session, ordering)));
}

fn sidebar_task_group_root(roots: &HashMap<Uuid, Uuid>, id: Uuid) -> Uuid {
    roots.get(&id).copied().unwrap_or(id)
}

/// Keep the existing sort inside each block and use the first member's
/// position as the block's sort key.
fn order_sidebar_task_groups(ids: &mut [Uuid], roots: &HashMap<Uuid, Uuid>) {
    if roots.is_empty() || ids.len() < 2 {
        return;
    }
    let mut first_positions = HashMap::with_capacity(ids.len());
    for (index, &id) in ids.iter().enumerate() {
        first_positions
            .entry(sidebar_task_group_root(roots, id))
            .or_insert(index);
    }
    ids.sort_by_cached_key(|&id| first_positions[&sidebar_task_group_root(roots, id)]);
}

/// Busy tasks stay in Today across the day boundary. Other tasks are grouped
/// by activity date. Related tasks share the newest member's date section,
/// and the ordering preference sorts the blocks and their members.
fn date_sidebar_groups(
    sessions: &[&AgentSession],
    dates: SidebarDateContext,
    roots: &HashMap<Uuid, Uuid>,
) -> [Vec<Uuid>; 6] {
    let mut grouped_sessions: [Vec<Uuid>; 6] = std::array::from_fn(|_| Vec::new());
    let date_index = |session: &AgentSession| {
        if session.is_busy() {
            SessionDateGroup::Today
        } else {
            session_date_group(sidebar_session_timestamp(session), dates)
        }
        .index()
    };
    let mut newest_dates = HashMap::new();
    if !roots.is_empty() {
        for session in sessions {
            let date = date_index(session);
            let newest = newest_dates
                .entry(sidebar_task_group_root(roots, session.id))
                .or_insert(date);
            *newest = (*newest).min(date);
        }
    }
    for session in sessions {
        let index = newest_dates
            .get(&sidebar_task_group_root(roots, session.id))
            .copied()
            .unwrap_or_else(|| date_index(session));
        grouped_sessions[index].push(session.id);
    }
    for group in &mut grouped_sessions {
        order_sidebar_task_groups(group, roots);
    }
    grouped_sessions
}

fn sidebar_task_group_connections(
    rows: &[SidebarRow],
    index: usize,
    id: Uuid,
    roots: &HashMap<Uuid, Uuid>,
) -> (bool, bool) {
    if roots.is_empty() {
        return (false, false);
    }
    let root = sidebar_task_group_root(roots, id);
    let connects = |row: Option<&SidebarRow>| match row {
        Some(SidebarRow::Session(neighbor)) => sidebar_task_group_root(roots, *neighbor) == root,
        _ => false,
    };
    (
        connects(index.checked_sub(1).and_then(|above| rows.get(above))),
        connects(rows.get(index + 1)),
    )
}

/// Whether a session's sidebar row shows given its owning daemon's
/// reachability: local tasks always list. A remote host's tasks list while
/// the host is connected — and keep listing through a drop once the host
/// has been online this app session — but a host that has never connected
/// this session hides its tasks entirely.
fn sidebar_task_visible_for_host(
    host: waku_client::DaemonKey,
    host_connected: impl Fn(Uuid) -> bool,
    host_seen_online: impl Fn(Uuid) -> bool,
) -> bool {
    match host {
        waku_client::DaemonKey::Local => true,
        waku_client::DaemonKey::Remote(host) => host_connected(host) || host_seen_online(host),
    }
}

fn project_sidebar_groups(
    sessions: &[&AgentSession],
    projectless_project_ids: &HashSet<Uuid>,
    starred: &HashSet<Uuid>,
) -> Vec<(SidebarGroup, Vec<Uuid>)> {
    let mut groups: Vec<(SidebarGroup, Vec<Uuid>)> = Vec::new();
    let mut indexes = HashMap::new();
    let mut projectless_sessions = Vec::new();
    for session in sessions {
        if projectless_project_ids.contains(&session.project_id) {
            projectless_sessions.push(session.id);
            continue;
        }
        let index = *indexes.entry(session.project_id).or_insert_with(|| {
            let index = groups.len();
            groups.push((SidebarGroup::Project(session.project_id), Vec::new()));
            index
        });
        groups[index].1.push(session.id);
    }
    if !projectless_sessions.is_empty() {
        groups.push((SidebarGroup::Projectless, projectless_sessions));
    }
    // Starred projects hoist above the rest — a stable sort, so first-seen
    // order keeps describing recency inside each half. Chats starts at the
    // foot in the recent order.
    groups.sort_by_key(|(group, _)| match group {
        SidebarGroup::Project(id) if starred.contains(id) => 0,
        SidebarGroup::Projectless => 2,
        _ => 1,
    });
    groups
}

fn order_project_sidebar_groups_manually(
    groups: &mut [(SidebarGroup, Vec<Uuid>)],
    starred: &HashSet<Uuid>,
    project_order: &[SidebarProjectOrderEntry],
) {
    let positions = project_order
        .iter()
        .enumerate()
        .map(|(index, entry)| (*entry, index))
        .collect::<HashMap<_, _>>();
    groups.sort_by_key(|(group, _)| match group {
        SidebarGroup::Project(project_id) => (
            usize::from(!starred.contains(project_id)),
            positions
                .get(&SidebarProjectOrderEntry::Project(*project_id))
                .copied()
                .unwrap_or(usize::MAX),
        ),
        SidebarGroup::Projectless => (
            1,
            positions
                .get(&SidebarProjectOrderEntry::Chats)
                .copied()
                .unwrap_or(usize::MAX),
        ),
        _ => (0, usize::MAX),
    });
}

fn sidebar_project_order_entry(group: SidebarGroup) -> Option<SidebarProjectOrderEntry> {
    match group {
        SidebarGroup::Project(project_id) => Some(SidebarProjectOrderEntry::Project(project_id)),
        SidebarGroup::Projectless => Some(SidebarProjectOrderEntry::Chats),
        _ => None,
    }
}

fn sidebar_project_order_entry_is_starred(
    entry: SidebarProjectOrderEntry,
    projects: &[Project],
) -> bool {
    match entry {
        SidebarProjectOrderEntry::Project(project_id) => projects
            .iter()
            .any(|project| project.id == project_id && project.starred),
        SidebarProjectOrderEntry::Chats => false,
    }
}

/// A sidebar group's fold keeps two tails: live rows past the default cap
/// reveal through "Show more", and once every live row is shown a "Show
/// dormant" row takes its place and reveals the dormant tail — a single
/// click never mixes the two.
fn visible_group_rows<Row: Copy>(
    live: &[Row],
    dormant: &[Row],
    default_visible: usize,
    revealed_extra_rows: usize,
    revealed_dormant_rows: usize,
) -> (Vec<Row>, Option<SidebarFold>) {
    let live_limit = default_visible.saturating_add(revealed_extra_rows);
    let mut visible =
        Vec::with_capacity(live_limit.min(live.len()) + dormant.len().min(revealed_dormant_rows));
    visible.extend(live.iter().take(live_limit).copied());
    visible.extend(dormant.iter().take(revealed_dormant_rows).copied());
    let fold = if live.len() > live_limit {
        Some(SidebarFold::More)
    } else if dormant.len() > revealed_dormant_rows {
        Some(SidebarFold::Dormant)
    } else {
        None
    };
    (visible, fold)
}

/// Deliverables have two exceptions to the ordinary group cap: unread rows
/// stay visible, and pinned rows do not consume a slot from that cap.
fn visible_deliverable_rows(
    live: &[(waku_client::DaemonKey, Uuid)],
    dormant: &[(waku_client::DaemonKey, Uuid)],
    states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    default_visible: usize,
    revealed_extra_rows: usize,
    revealed_dormant_rows: usize,
) -> (Vec<(waku_client::DaemonKey, Uuid)>, Option<SidebarFold>) {
    let live_limit = default_visible.saturating_add(revealed_extra_rows);
    let mut visible = Vec::with_capacity(live.len().min(live_limit) + dormant.len());
    let mut counted = 0;
    let mut has_hidden_live = false;
    for &(key, id) in live {
        let deliverable = states
            .get(&key)
            .and_then(|state| state.deliverables.iter().find(|item| item.id == id));
        let pinned = deliverable.is_some_and(|item| item.pinned_at.is_some());
        let unread = deliverable
            .is_some_and(|item| item.viewed_at.is_none_or(|viewed| viewed < item.updated_at));
        if pinned || unread || counted < live_limit {
            visible.push((key, id));
            if !pinned {
                counted += 1;
            }
        } else {
            has_hidden_live = true;
        }
    }
    visible.extend(dormant.iter().take(revealed_dormant_rows).copied());
    let fold = if has_hidden_live {
        Some(SidebarFold::More)
    } else if dormant.len() > revealed_dormant_rows {
        Some(SidebarFold::Dormant)
    } else {
        None
    };
    (visible, fold)
}

fn sidebar_project_is_projectless(project: &Project, projectless_root: Option<&Path>) -> bool {
    projectless_root.is_some_and(|root| project.path.starts_with(root))
}

fn persisted_sidebar_branch_label(workspace: &SessionWorkspace) -> Option<&str> {
    match workspace {
        SessionWorkspace::Local => None,
        SessionWorkspace::NewWorktree { base_branch } => base_branch.as_deref(),
        SessionWorkspace::Worktree { name, .. } => Some(name.as_str()),
    }
    .filter(|branch| !branch.is_empty())
}

pub(super) fn mix_str(hash: u64, value: &str) -> u64 {
    value
        .bytes()
        .fold(hash, |hash, byte| mix(hash, byte as u64))
}

fn sidebar_status_rank(status: SessionStatus) -> u64 {
    match status {
        SessionStatus::Idle => 0,
        SessionStatus::Connecting => 1,
        SessionStatus::Working => 2,
        SessionStatus::Background => 3,
        SessionStatus::Waiting => 4,
        SessionStatus::Failed => 5,
    }
}

/// The state a sidebar pull-request badge reports. `Draft` is its own shape
/// because the glyph carries the state — color only reinforces it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SidebarPullRequestState {
    Open,
    Draft,
    Merged,
    Closed,
}

pub(super) struct SidebarPullRequestBadge {
    pub state: SidebarPullRequestState,
    pub number: u64,
    pub others: usize,
    pub title: String,
    pub check_status: Option<waku_client::PullRequestCheckStatus>,
    pub review_decision: Option<waku_client::PullRequestReviewDecision>,
}

pub(super) fn pull_request_class(
    entry: &waku_client::PullRequestSummary,
) -> SidebarPullRequestState {
    match (entry.state, entry.is_draft) {
        (waku_client::PullRequestState::Open, true) => SidebarPullRequestState::Draft,
        (waku_client::PullRequestState::Open, false) => SidebarPullRequestState::Open,
        (waku_client::PullRequestState::Merged, _) => SidebarPullRequestState::Merged,
        (waku_client::PullRequestState::Closed, _) => SidebarPullRequestState::Closed,
    }
}

/// The span in which a pull request can be this session's own work: from the
/// first turn's start to the newest turn's end. `None` on the upper bound
/// means the window is still open — a turn is in flight or none has settled
/// — so a pull request created right now is still attributable. A session can
/// only produce pull requests while it is working; anything created before
/// its first turn or after its last one ended belongs to somebody else.
pub(super) fn session_pull_request_window(session: &AgentSession) -> (u64, Option<u64>) {
    let since = session
        .turns
        .first()
        .map(|turn| turn.started_at)
        .unwrap_or(session.created_at);
    let until = session.turns.last().and_then(|turn| turn.completed_at);
    (since, until)
}

/// The pull requests attributable to a session's activity window — the set
/// the sidebar badge collapses and the header chip menus from.
pub(super) fn session_pull_requests_in_window<'a>(
    entries: &'a [waku_client::PullRequestSummary],
    window: (u64, Option<u64>),
) -> Vec<&'a waku_client::PullRequestSummary> {
    let (since, until) = window;
    entries
        .iter()
        .filter(|entry| {
            entry.created_at.map_or(true, |created| {
                created >= since && until.map_or(true, |until| created <= until)
            })
        })
        .collect()
}

/// Collapses a session's pull requests into the one badge its row shows: a
/// state glyph for the aggregate — draft only when every one is a draft, open
/// when any is, merged when all are, closed otherwise — plus the lowest
/// number in that class, which is usually the pull request the session opened
/// first. `others` counts the remainder, so `#123 +2` reads as "two more".
/// `window` bounds attribution by when the pull request was created; a host
/// that reports no creation time keeps its row rather than losing it.
pub(super) fn sidebar_pull_request_badge(
    entries: &[waku_client::PullRequestSummary],
    window: (u64, Option<u64>),
) -> Option<SidebarPullRequestBadge> {
    let entries = session_pull_requests_in_window(entries, window);
    if entries.is_empty() {
        return None;
    }
    let all_draft = entries
        .iter()
        .all(|entry| entry.state == waku_client::PullRequestState::Open && entry.is_draft);
    let state = if all_draft {
        SidebarPullRequestState::Draft
    } else if entries
        .iter()
        .any(|entry| entry.state == waku_client::PullRequestState::Open)
    {
        SidebarPullRequestState::Open
    } else if entries
        .iter()
        .all(|entry| entry.state == waku_client::PullRequestState::Merged)
    {
        SidebarPullRequestState::Merged
    } else {
        SidebarPullRequestState::Closed
    };
    let primary = entries
        .iter()
        .filter(|entry| {
            pull_request_class(entry) == state
                || (state == SidebarPullRequestState::Open
                    && entry.state == waku_client::PullRequestState::Open)
        })
        .min_by_key(|entry| entry.number)
        .or_else(|| entries.iter().min_by_key(|entry| entry.number))?;
    Some(SidebarPullRequestBadge {
        state,
        number: primary.number,
        others: entries.len() - 1,
        title: primary.title.clone(),
        check_status: primary.check_status,
        review_decision: primary.review_decision,
    })
}

pub(super) fn sidebar_pull_request_icon(state: SidebarPullRequestState) -> &'static str {
    match state {
        SidebarPullRequestState::Open => "icons/git-pull-request.svg",
        SidebarPullRequestState::Draft => "icons/git-pull-request-draft.svg",
        SidebarPullRequestState::Merged => "icons/git-merge.svg",
        SidebarPullRequestState::Closed => "icons/git-pull-request-closed.svg",
    }
}

/// The state an issue badge reports. GitHub splits `Closed` on
/// `stateReason`: completed issues get the done purple, not-planned ones
/// the muted circle-slash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SidebarIssueState {
    Open,
    Closed,
    NotPlanned,
}

pub(super) fn issue_class(entry: &waku_client::IssueSummary) -> SidebarIssueState {
    match (entry.state, entry.state_reason) {
        (waku_client::IssueState::Open, _) => SidebarIssueState::Open,
        (waku_client::IssueState::Closed, Some(waku_client::IssueStateReason::NotPlanned)) => {
            SidebarIssueState::NotPlanned
        }
        (waku_client::IssueState::Closed, _) => SidebarIssueState::Closed,
    }
}

/// The glyphs track GitHub's octicons: `circle-dot` for open,
/// `circle-check` for a completed close, `ban` for not-planned.
pub(super) fn sidebar_issue_icon(state: SidebarIssueState) -> &'static str {
    match state {
        SidebarIssueState::Open => "icons/circle-dot.svg",
        SidebarIssueState::Closed => "icons/circle-check.svg",
        SidebarIssueState::NotPlanned => "icons/ban.svg",
    }
}

pub(super) fn sidebar_issue_color(theme: &Theme, state: SidebarIssueState) -> Hsla {
    match state {
        SidebarIssueState::Open => theme.success,
        SidebarIssueState::Closed => theme.done,
        SidebarIssueState::NotPlanned => theme.text_tertiary,
    }
}

pub(super) fn sidebar_issue_state_label(state: SidebarIssueState) -> String {
    match state {
        SidebarIssueState::Open => tr!("github.issue_open"),
        SidebarIssueState::Closed => tr!("github.issue_closed"),
        SidebarIssueState::NotPlanned => tr!("github.issue_not_planned"),
    }
}

/// The ink a row's draft preview line wears: Subtle blends with the detail
/// line, Loud keeps the alert-red treatment the preview shipped with.
pub(super) fn sidebar_draft_preview_color(theme: &Theme, color: SidebarDraftPreviewColor) -> Hsla {
    match color {
        SidebarDraftPreviewColor::Subtle => theme.text_tertiary,
        SidebarDraftPreviewColor::Accent => theme.accent,
        SidebarDraftPreviewColor::Loud => theme.danger,
    }
}

pub(super) fn sidebar_pull_request_color(theme: &Theme, state: SidebarPullRequestState) -> Hsla {
    match state {
        SidebarPullRequestState::Open => theme.success,
        SidebarPullRequestState::Draft => theme.text_tertiary,
        SidebarPullRequestState::Merged => theme.done,
        SidebarPullRequestState::Closed => theme.danger,
    }
}

pub(super) fn sidebar_pull_request_state_label(state: SidebarPullRequestState) -> String {
    match state {
        SidebarPullRequestState::Open => tr!("sidebar.pull_request_open"),
        SidebarPullRequestState::Draft => tr!("sidebar.pull_request_draft"),
        SidebarPullRequestState::Merged => tr!("sidebar.pull_request_merged"),
        SidebarPullRequestState::Closed => tr!("sidebar.pull_request_closed"),
    }
}

/// The checks glyph sits after the PR number; the hourglass stays static —
/// the badge already refreshes on a scan cadence, so spinning adds motion
/// without adding information.
pub(super) fn sidebar_check_status_icon(
    status: waku_client::PullRequestCheckStatus,
) -> &'static str {
    match status {
        waku_client::PullRequestCheckStatus::Passing => "icons/check.svg",
        waku_client::PullRequestCheckStatus::Pending => "icons/hourglass.svg",
        waku_client::PullRequestCheckStatus::Failing => "icons/x-bold.svg",
    }
}

pub(super) fn sidebar_check_status_color(
    theme: &Theme,
    status: waku_client::PullRequestCheckStatus,
) -> Hsla {
    match status {
        waku_client::PullRequestCheckStatus::Passing => theme.success,
        waku_client::PullRequestCheckStatus::Pending => theme.warning,
        waku_client::PullRequestCheckStatus::Failing => theme.danger,
    }
}

pub(super) fn sidebar_check_status_label(status: waku_client::PullRequestCheckStatus) -> String {
    match status {
        waku_client::PullRequestCheckStatus::Passing => {
            tr!("sidebar.pull_request_checks_passing")
        }
        waku_client::PullRequestCheckStatus::Pending => {
            tr!("sidebar.pull_request_checks_pending")
        }
        waku_client::PullRequestCheckStatus::Failing => {
            tr!("sidebar.pull_request_checks_failing")
        }
    }
}

pub(super) fn sidebar_review_decision_icon(
    decision: waku_client::PullRequestReviewDecision,
) -> &'static str {
    match decision {
        waku_client::PullRequestReviewDecision::Approved => "icons/check.svg",
        waku_client::PullRequestReviewDecision::ChangesRequested => "icons/file-diff.svg",
        waku_client::PullRequestReviewDecision::ReviewRequired => "icons/eye.svg",
    }
}

pub(super) fn sidebar_review_decision_color(
    theme: &Theme,
    decision: waku_client::PullRequestReviewDecision,
) -> Hsla {
    match decision {
        waku_client::PullRequestReviewDecision::Approved => theme.success,
        waku_client::PullRequestReviewDecision::ChangesRequested => theme.danger,
        waku_client::PullRequestReviewDecision::ReviewRequired => theme.warning,
    }
}

fn sidebar_review_decision_label(decision: waku_client::PullRequestReviewDecision) -> String {
    match decision {
        waku_client::PullRequestReviewDecision::Approved => {
            tr!("sidebar.pull_request_review_approved")
        }
        waku_client::PullRequestReviewDecision::ChangesRequested => {
            tr!("sidebar.pull_request_review_changes")
        }
        waku_client::PullRequestReviewDecision::ReviewRequired => {
            tr!("sidebar.pull_request_review_required")
        }
    }
}

pub(super) fn sidebar_pull_request_tooltip(badge: &SidebarPullRequestBadge) -> String {
    let state = sidebar_pull_request_state_label(badge.state);
    let mut tooltip = if badge.others == 0 {
        tr!(
            "sidebar.pull_request",
            number = badge.number,
            state = state,
            title = badge.title
        )
    } else {
        tr!(
            "sidebar.pull_request_more",
            number = badge.number,
            state = state,
            title = badge.title,
            count = badge.others
        )
    };
    if let Some(status) = badge.check_status {
        tooltip.push_str(" · ");
        tooltip.push_str(&sidebar_check_status_label(status));
    }
    if let Some(decision) = badge.review_decision {
        tooltip.push_str(" · ");
        tooltip.push_str(&sidebar_review_decision_label(decision));
    }
    tooltip
}

/// Compact "how long ago" for the sidebar: "just now", then one coarse unit —
/// "5m", "3h", "420d". Days are the largest unit so a glance still reads as a
/// count rather than a date.
pub(super) fn format_time_ago(seconds: u64) -> String {
    match seconds {
        0..=59 => tr!("sidebar.just_now"),
        60..=3_599 => tr!("sidebar.minutes_ago", count = seconds / 60),
        3_600..=86_399 => tr!("sidebar.hours_ago", count = seconds / 3_600),
        _ => tr!("sidebar.days_ago", count = seconds / 86_400),
    }
}

/// One row of the virtualized sidebar session history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SidebarRow {
    /// Opens the window-wide command palette and scrolls with history.
    Search,
    /// Opens the Projects page and scrolls with history.
    Projects,
    /// Opens the GitHub notification inbox and scrolls with history.
    Inbox,
    /// Reveals the next batch of finished employees in the boss's Outcomes
    /// group.
    BossShowMore(waku_client::DaemonKey),
    /// Reveals the next batch of finished employees in the boss's Errands
    /// group.
    ErrandsShowMore(waku_client::DaemonKey),
    EmployeesShowMore(waku_client::DaemonKey),
    Boss(waku_client::DaemonKey),
    /// The active coordinator in its Boss's section while its task is open.
    BossRequest(Uuid),
    Counsel(waku_client::DaemonKey),
    /// A daemon-managed planning session — the boss's own document, so the
    /// row sits under the boss like an employee but carries the plan's idea
    /// and kind label instead of a persona's name and job.
    Planning(Uuid),
    Employee(Uuid),
    /// A boss-published file or folder in the Recent deliverables group.
    Deliverable(waku_client::DaemonKey, Uuid),
    /// Group header; the first row also carries the sidebar actions.
    Header(SidebarGroup),
    /// A started session.
    Session(Uuid),
    /// A terminal in the Terminals group.
    Terminal(Uuid),
    /// Reveals the next batch of older sessions in a project section.
    ShowMore(SidebarGroup),
    /// Reveals the next batch of dormant sessions in a project section —
    /// replaces ShowMore once every live session in the group is shown.
    ShowDormant(SidebarGroup),
    ShowOlderTasks(SidebarGroup, usize),
    /// Spacing between date groups.
    GroupSpacer,
    /// Spacing after a collapsible group, compact while its rows are hidden.
    CollapsibleGroupSpacer {
        collapsed: bool,
    },
}

/// A sidebar multi-selection member — a task row or a deliverable row.
/// Deliverables key on the publishing daemon plus the record's own id, so
/// the same file published by two daemons selects independently.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum SidebarSelection {
    Session(Uuid),
    Deliverable(waku_client::DaemonKey, Uuid),
}

/// Which tail a project group's fold row reveals next: the live sessions
/// past the default cap, then the dormant tail once live is exhausted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarFold {
    More,
    Dormant,
    OlderTasks(usize),
}

impl SidebarFold {
    fn row(self, group: SidebarGroup) -> SidebarRow {
        match self {
            Self::More => SidebarRow::ShowMore(group),
            Self::Dormant => SidebarRow::ShowDormant(group),
            Self::OlderTasks(count) => SidebarRow::ShowOlderTasks(group, count),
        }
    }
}

/// The multi-selection member a row stands for — `Planning` rows carry a
/// session the same way `Session` rows do, and `Deliverable` rows select
/// by daemon key plus record id.
fn sidebar_row_selection(row: &SidebarRow) -> Option<SidebarSelection> {
    match row {
        SidebarRow::Session(id) | SidebarRow::Planning(id) => Some(SidebarSelection::Session(*id)),
        SidebarRow::Deliverable(key, id) => Some(SidebarSelection::Deliverable(*key, *id)),
        _ => None,
    }
}

/// The header a sidebar row belongs to — the row's own index for a header,
/// else the nearest preceding `Header` in the flat snapshot; `None` for the
/// chrome rows above the first group and for the boss row that opens a new
/// roster block. Group-local Option engagement uses it to bound the region
/// the hover arm covers.
fn sidebar_row_group_header(rows: &[SidebarRow], index: usize) -> Option<usize> {
    if matches!(rows.get(index), Some(SidebarRow::Boss(_))) {
        return None;
    }
    rows.get(..=index)?
        .iter()
        .rposition(|row| matches!(row, SidebarRow::Header(_)))
}

/// Which occurrence of its group a header row is. Employee-section headers
/// repeat once per boss, so the group alone cannot name a header's focus
/// handle, hover group, or element id — those need the header's position
/// among the same-group headers in this snapshot, which stays stable while
/// the roster keeps its order.
fn sidebar_group_header_occurrence(rows: &[SidebarRow], index: usize) -> usize {
    let Some(SidebarRow::Header(group)) = rows.get(index) else {
        return 0;
    };
    rows[..index]
        .iter()
        .filter(|row| matches!(row, SidebarRow::Header(other) if other == group))
        .count()
}

/// The session a row navigates to — `Planning` rows carry a session the
/// same way `Session` rows do, so every traversal that walks "the session
/// rows" (⌘D, ⌘1–9, multi-select ranges, landing indexes) sees them.
pub(super) fn sidebar_row_session_id(row: &SidebarRow) -> Option<Uuid> {
    match sidebar_row_selection(row) {
        Some(SidebarSelection::Session(id)) => Some(id),
        _ => None,
    }
}

fn sidebar_selection_row_index(rows: &[SidebarRow], member: SidebarSelection) -> Option<usize> {
    rows.iter()
        .position(|row| sidebar_row_selection(row) == Some(member))
}

fn sidebar_multi_selection_range(
    rows: &[SidebarRow],
    anchor: Option<SidebarSelection>,
    selected_deliverable: Option<SidebarSelection>,
    selected_session: Option<Uuid>,
    member: SidebarSelection,
) -> Option<&[SidebarRow]> {
    let target = sidebar_selection_row_index(rows, member)?;
    let anchor = anchor
        .into_iter()
        .chain(selected_deliverable)
        .chain(selected_session.map(SidebarSelection::Session))
        .find_map(|candidate| sidebar_selection_row_index(rows, candidate))
        .unwrap_or(target);
    Some(&rows[anchor.min(target)..=anchor.max(target)])
}

pub(super) fn sidebar_session_row_index(rows: &[SidebarRow], session_id: Uuid) -> Option<usize> {
    rows.iter()
        .position(|row| sidebar_row_session_id(row) == Some(session_id))
}

/// Headers, spacers, and folded-group controls are not sessions in the list.
pub(super) fn sidebar_jump_skips_session(
    rows: &[SidebarRow],
    from: Option<Uuid>,
    target: Uuid,
) -> bool {
    let sessions: Vec<_> = rows.iter().filter_map(sidebar_row_session_id).collect();
    let Some(from_index) =
        from.and_then(|id| sessions.iter().position(|candidate| *candidate == id))
    else {
        return false;
    };
    sessions
        .iter()
        .position(|id| *id == target)
        .is_some_and(|to_index| from_index.abs_diff(to_index) > 1)
}

/// The first session row at-or-below `position` that `is_available` accepts,
/// scanning downward and wrapping to the top. Non-session rows are skipped.
pub(super) fn next_sidebar_session_in_rows(
    rows: &[SidebarRow],
    position: usize,
    is_available: impl Fn(Uuid) -> bool,
) -> Option<Uuid> {
    if rows.is_empty() {
        return None;
    }
    let start = position % rows.len();
    (0..rows.len())
        .map(|offset| (start + offset) % rows.len())
        .filter_map(|index| sidebar_row_session_id(&rows[index]))
        .find(|session_id| is_available(*session_id))
}

/// Sessions reachable by ⌘1–⌘9, in displayed order. Reading the row snapshot
/// — rather than re-walking sessions — means folded groups, project "show
/// more" overflow, and the pinned-first layout all apply for free.
fn sidebar_shortcut_target_ids(rows: &[SidebarRow]) -> impl Iterator<Item = Uuid> + '_ {
    rows.iter().filter_map(sidebar_row_session_id)
}

/// The label a row chip advertises — "⌘3" on macOS, "Ctrl+3" elsewhere.
pub(super) fn sidebar_shortcut_chip_label(index: usize) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{}", index + 1)
    } else {
        format!("Ctrl+{}", index + 1)
    }
}

fn sidebar_header_height(group: SidebarGroup) -> f32 {
    match group {
        SidebarGroup::Terminals | SidebarGroup::Deliverables => SIDEBAR_ACTION_ROW_HEIGHT,
        SidebarGroup::Planning
        | SidebarGroup::Errands
        | SidebarGroup::Outcomes
        | SidebarGroup::Waiting
        | SidebarGroup::Employees => SIDEBAR_ROSTER_HEADER_HEIGHT,
        _ => SIDEBAR_GROUP_HEADER_HEIGHT,
    }
}

fn sidebar_header_top_gap(group: SidebarGroup) -> f32 {
    match group {
        SidebarGroup::Terminals | SidebarGroup::Deliverables => SIDEBAR_ACTION_ROW_GAP,
        SidebarGroup::Planning
        | SidebarGroup::Errands
        | SidebarGroup::Outcomes
        | SidebarGroup::Waiting
        | SidebarGroup::Employees => SIDEBAR_ROSTER_HEADER_TOP_GAP,
        _ => 0.,
    }
}

fn sidebar_row_height(row: SidebarRow, font_size: f32) -> Pixels {
    px(match row {
        SidebarRow::Search | SidebarRow::Projects | SidebarRow::Inbox => {
            SIDEBAR_ACTION_ROW_HEIGHT + SIDEBAR_ACTION_ROW_GAP
        }
        SidebarRow::Header(group) => {
            let bottom = if group == SidebarGroup::Deliverables {
                SIDEBAR_GROUP_HEADER_BOTTOM_GAP
            } else {
                0.
            };
            sidebar_header_top_gap(group) + sidebar_header_height(group) + bottom
        }
        SidebarRow::Session(_)
        | SidebarRow::Deliverable(..)
        | SidebarRow::Employee(_)
        | SidebarRow::Planning(_)
        | SidebarRow::BossRequest(_)
        | SidebarRow::Terminal(_) => NavigationRow::STANDARD.step(font_size),
        SidebarRow::Boss(_) | SidebarRow::Counsel(_) => NavigationRow::IDENTITY.step(font_size),
        SidebarRow::BossShowMore(_)
        | SidebarRow::ErrandsShowMore(_)
        | SidebarRow::EmployeesShowMore(_)
        | SidebarRow::ShowMore(_)
        | SidebarRow::ShowDormant(_)
        | SidebarRow::ShowOlderTasks(..) => SIDEBAR_SHOW_MORE_ROW_HEIGHT,
        SidebarRow::GroupSpacer => SIDEBAR_GROUP_SPACER_HEIGHT,
        SidebarRow::CollapsibleGroupSpacer { collapsed } => {
            if collapsed {
                SIDEBAR_GROUP_HEADER_BOTTOM_GAP
            } else {
                SIDEBAR_GROUP_SPACER_HEIGHT
            }
        }
    })
}

#[derive(Clone, Copy)]
pub(super) struct SidebarStickyTask {
    pinned_start: usize,
    pinned_end: usize,
    header: usize,
    task: usize,
}

impl SidebarStickyTask {
    fn height(
        self,
        row_height: impl Fn(SidebarRow) -> Pixels + Copy,
        rows: &[SidebarRow],
    ) -> Pixels {
        row_height(rows[self.header]) + row_height(rows[self.task])
    }

    fn needs_sticky(
        self,
        row_height: impl Fn(SidebarRow) -> Pixels + Copy,
        rows: &[SidebarRow],
        top: ListOffset,
        height: Pixels,
    ) -> bool {
        let mut space = height - self.height(row_height, rows);
        if space <= Pixels::ZERO || top.item_ix >= self.pinned_end {
            return false;
        }
        space += top.offset_in_item;
        // Stop at the viewport edge even if there are thousands of pinned tasks.
        for (offset, row) in rows[top.item_ix..self.pinned_end].iter().enumerate() {
            space -= row_height(*row);
            if space < Pixels::ZERO {
                return top.item_ix + offset >= self.pinned_start;
            }
        }
        false
    }
}

#[derive(Clone, Copy)]
enum SidebarEdge {
    Above,
    Below,
}

fn sidebar_offscreen_edge(list: &ListState, index: usize) -> Option<SidebarEdge> {
    if index < list.logical_scroll_top().item_ix {
        return Some(SidebarEdge::Above);
    }

    // Check after prepaint, when every row intersecting the viewport has been measured.
    let viewport = list.viewport_bounds();
    match list.bounds_for_item(index) {
        Some(bounds) if bounds.bottom() <= viewport.top() => Some(SidebarEdge::Above),
        Some(bounds) if bounds.top() < viewport.bottom() => None,
        _ => Some(SidebarEdge::Below),
    }
}

fn sidebar_bottom_aligned_offset(
    row_height: impl Fn(SidebarRow) -> Pixels + Copy,
    rows: &[SidebarRow],
    target: usize,
    viewport_height: Pixels,
) -> ListOffset {
    let mut item_ix = target;
    let mut height = row_height(rows[target]);
    while item_ix > 0 && height < viewport_height {
        item_ix -= 1;
        height += row_height(rows[item_ix]);
    }
    ListOffset {
        item_ix,
        offset_in_item: (height - viewport_height).max(Pixels::ZERO),
    }
}

fn sidebar_reveal_offset(
    row_height: impl Fn(SidebarRow) -> Pixels + Copy,
    rows: &[SidebarRow],
    index: usize,
    top: ListOffset,
    viewport_height: Pixels,
) -> Option<ListOffset> {
    if viewport_height <= Pixels::ZERO {
        return None;
    }
    let item_top = if index >= top.item_ix {
        rows[top.item_ix..index]
            .iter()
            .copied()
            .map(row_height)
            .sum::<Pixels>()
            - top.offset_in_item
    } else {
        -rows[index..top.item_ix.min(rows.len())]
            .iter()
            .copied()
            .map(row_height)
            .sum::<Pixels>()
            - top.offset_in_item
    };
    if item_top < Pixels::ZERO {
        Some(ListOffset {
            item_ix: index,
            offset_in_item: Pixels::ZERO,
        })
    } else if item_top + row_height(rows[index]) > viewport_height {
        Some(sidebar_bottom_aligned_offset(
            row_height,
            rows,
            index,
            viewport_height,
        ))
    } else {
        None
    }
}

fn reveal_sidebar_list_row(
    row_height: impl Fn(SidebarRow) -> Pixels + Copy,
    list: &ListState,
    rows: &[SidebarRow],
    index: usize,
    sticky_task: Option<SidebarStickyTask>,
    history_height: Pixels,
) {
    // Changed rows may not have measured bounds yet. Computed sidebar heights
    // let us check visibility without mistaking an unmeasured row for a hidden one.
    let top = list.logical_scroll_top();
    let mut height = history_height;
    if let Some(sticky) =
        sticky_task.filter(|sticky| sticky.needs_sticky(row_height, rows, top, height))
    {
        if index == sticky.task {
            return;
        }
        if index < sticky.pinned_end {
            height -= sticky.height(row_height, rows);
        }
    }
    if let Some(offset) = sidebar_reveal_offset(row_height, rows, index, top, height) {
        list.scroll_to(offset);
    }
}

fn splice_sidebar_rows(
    font_size: f32,
    list: &ListState,
    previous: &[SidebarRow],
    rows: &[SidebarRow],
) {
    let prefix = previous
        .iter()
        .zip(rows)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = previous[prefix..]
        .iter()
        .rev()
        .zip(rows[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let top = list.logical_scroll_top();
    // Keep the same row under the viewport's top edge even when a changed
    // range surrounds it. If that row departed, retain its row offset.
    let anchor = previous.get(top.item_ix).and_then(|row| {
        rows.iter()
            .enumerate()
            .filter(|(_, candidate)| *candidate == row)
            .min_by_key(|(index, _)| index.abs_diff(top.item_ix))
            .map(|(index, _)| index)
    });
    list.splice(
        prefix..previous.len() - suffix,
        rows.len() - prefix - suffix,
    );
    list.clone()
        .with_uniform_item_height(px(NavigationRow::STANDARD.step(font_size)));
    list.scroll_to(ListOffset {
        item_ix: anchor
            .unwrap_or(top.item_ix)
            .min(rows.len().saturating_sub(1)),
        offset_in_item: top.offset_in_item,
    });
}

pub(super) enum SessionRowSurface {
    Sidebar {
        grouped_by_project: bool,
        group_alt: bool,
        hovered: bool,
    },
    BigPicture,
    Palette,
}

impl Waku {
    pub(super) fn window_drag_region(
        &self,
        region: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Windows drags from the hit test, not from a mouse-move handler:
        // `DefWindowProc` moves the window once the region reports itself as
        // caption, and performs the user's configured double-click action.
        #[cfg(target_os = "windows")]
        let region = region.window_control_area(gpui::WindowControlArea::Drag);

        region
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    crate::platform::titlebar_double_click(window);
                }
            })
            .on_mouse_down_out(cx.listener(|this, _, _, _| {
                this.header_drag_armed = false;
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.header_drag_armed = true;
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.header_drag_armed = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, _, window, _| {
                if this.header_drag_armed {
                    this.header_drag_armed = false;
                    crate::platform::start_window_move(window);
                }
            }))
    }
    // ── Sidebar ────────────────────────────────────────────────────────────

    fn render_fps_counter(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let fps = self.fps_value;
        let dot = if fps == 0 {
            theme.text_ghost
        } else if fps >= 55 {
            theme.success
        } else if fps >= 30 {
            theme.warning
        } else {
            theme.danger
        };
        div()
            .flex_none()
            .h(px(26.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(sp(12.5))
            .line_height(sp(0.0))
            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot))
            .child(
                div()
                    .text_color(theme.text_tertiary)
                    .font_family(crate::fonts::current(cx).code)
                    .child(SharedString::from(format!("{fps} FPS"))),
            )
    }

    fn render_sidebar_toggle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("toggle-sidebar")
            .w(px(26.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .hover(|element| element.bg(theme.overlay))
            .tooltip(Tooltip::text_with_action(
                tr!("menu.toggle_sidebar"),
                &ToggleSidebar,
            ))
            .child(icon("icons/panel-left.svg", 14.0, theme.text_tertiary))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.set_sidebar_visible(!this.sidebar_visible, cx);
            }))
    }

    /// Mouse twin of GoToNextUnreadCompletion (⌘D): live
    /// while an off-screen task is unread — blocked on its user, or holding an
    /// unseen finished turn. A blocked target earns a red X; a target in a
    /// starred project carries a star — accent while it holds something
    /// unread, subdued once the unseen queue is drained and a seen task
    /// merely leads the idle rotation; anything else carries the same
    /// informational-blue dot the sidebar draws in that row's status slot.
    fn render_unseen_completion_bell(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let rows = self.sidebar_rows_cached();
        let selected = self.state.selected_session;
        let pending = self
            .pending_session_activation
            .map(|pending| pending.session_id);
        let starred = sessions::starred_project_ids(&self.state.projects);
        let dormant =
            sessions::dormant_session_ids(&self.state.sessions, self.state.dormant_after_days);
        let unread_target = sessions::next_unread_completion(
            &self.state.sessions,
            &self.state.unseen_completions,
            &self.boss_ui.states,
            &rows,
            selected,
            pending,
            &dormant,
            None,
            None,
        );
        // The badge describes where ⌘D actually lands — which may be a
        // starred project's seen-but-idle task once the unseen queue is
        // drained. An exhausted sweep previews where the next sweep starts.
        let sweep = self.live_unread_sweep();
        let mut target = sessions::next_attention_target(
            &self.state.sessions,
            &self.state.projects,
            &self.state.unseen_completions,
            &self.boss_ui.states,
            &rows,
            selected,
            pending,
            &dormant,
            sweep,
            None,
            self.state.starred_idle_before_unseen,
            self.state.prefer_starred_when_nothing_unread,
        );
        if target.is_none() && sweep.is_some() {
            target = sessions::next_attention_target(
                &self.state.sessions,
                &self.state.projects,
                &self.state.unseen_completions,
                &self.boss_ui.states,
                &rows,
                selected,
                pending,
                &dormant,
                None,
                None,
                self.state.starred_idle_before_unseen,
                self.state.prefer_starred_when_nothing_unread,
            );
        }
        let enabled = unread_target.is_some();
        // A blocked or failed task outranks plain completions, so the
        // target being one is what the badge warns about. A deliverable
        // target carries no session status to warn about — it reads as the
        // same informational-blue dot its row carries.
        let target_session = match target {
            Some(sessions::UnreadTarget::Session(session_id)) => Some(session_id),
            _ => None,
        };
        let blocked = target_session.is_some_and(|session_id| {
            self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && matches!(
                        session.status,
                        SessionStatus::Waiting | SessionStatus::Failed
                    )
            })
        });
        let starred_target = target_session.is_some_and(|session_id| {
            self.state
                .sessions
                .iter()
                .any(|session| session.id == session_id && starred.contains(&session.project_id))
        });
        let target_unseen = target_session
            .is_some_and(|session_id| self.state.unseen_completions.contains_key(&session_id));
        div()
            .id("unseen-completion-bell")
            .w(px(26.0))
            .h(px(26.0))
            .flex_none()
            .relative()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .tooltip(Tooltip::text_with_action(
                tr!("command_palette.go_to_next_unread_completion"),
                &GoToNextUnreadCompletion,
            ))
            .when(enabled, |element| {
                element
                    .hover(|element| element.bg(theme.overlay))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.go_to_next_unread_completion_action(
                            &GoToNextUnreadCompletion,
                            window,
                            cx,
                        );
                    }))
            })
            .child(
                icon("icons/bell.svg", 14.0, theme.text_tertiary)
                    .when(!enabled, |icon| icon.opacity(0.35)),
            )
            .when(enabled || starred_target, |element| {
                element.child(if blocked {
                    div().absolute().top(px(2.0)).right(px(2.0)).child(icon(
                        "icons/x-bold.svg",
                        8.0,
                        theme.danger,
                    ))
                } else if starred_target {
                    div().absolute().top(px(1.0)).right(px(1.0)).child(icon(
                        "icons/star-filled.svg",
                        9.0,
                        if target_unseen {
                            theme.favorite
                        } else {
                            theme.text_secondary
                        },
                    ))
                } else {
                    div()
                        .absolute()
                        .top(px(3.0))
                        .right(px(3.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(theme.info)
                })
            })
    }

    pub(super) fn render_history_button(
        &self,
        id: &'static str,
        icon_path: &'static str,
        enabled: bool,
        navigate_back: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let (label, action): (String, &dyn gpui::Action) = if navigate_back {
            (tr!("navigation.back"), &NavigateBack)
        } else {
            (tr!("navigation.forward"), &NavigateForward)
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .w(px(26.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .tooltip(Tooltip::text_with_action(label, action))
            .when(!enabled, |element| element.opacity(0.35))
            .when(enabled, |element| {
                element
                    .hover(|element| element.bg(theme.overlay))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if navigate_back {
                            this.navigate_back_action(&NavigateBack, window, cx);
                        } else {
                            this.navigate_forward_action(&NavigateForward, window, cx);
                        }
                    }))
            })
            .child(icon(icon_path, 14.0, theme.text_tertiary))
    }

    fn render_sidebar_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-titlebar")
            .h(px(48.0))
            .flex_none()
            .flex()
            .items_center()
            .children(self.render_client_window_controls(
                super::window_chrome::WindowControlSide::Left,
                window,
                cx,
            ))
            .child(
                self.window_drag_region(
                    div()
                        .id("sidebar-traffic-light-drag-region")
                        .w(px(TRAFFIC_LIGHT_CLEARANCE))
                        .h_full()
                        .flex_none(),
                    cx,
                ),
            )
            .child(self.render_sidebar_toggle(cx))
            .child(self.render_unseen_completion_bell(cx).ml(px(6.0)))
            .child(
                div()
                    .ml(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(self.render_history_button(
                        "navigate-back",
                        "icons/arrow-left.svg",
                        !self.session_navigation.back.is_empty(),
                        true,
                        cx,
                    ))
                    .child(self.render_history_button(
                        "navigate-forward",
                        "icons/arrow-right.svg",
                        !self.session_navigation.forward.is_empty(),
                        false,
                        cx,
                    )),
            )
            .child(self.window_drag_region(
                div().id("sidebar-titlebar-drag-region").h_full().flex_1(),
                cx,
            ))
    }

    fn render_sidebar_header_actions(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let menu = self.menu_handle("sidebar-options", cx);
        let menu_open = menu.is_open();
        let weak = cx.entity().downgrade();
        let grouping = self.state.sidebar_grouping;
        let ordering = self.state.sidebar_ordering;
        let project_ordering = self.state.sidebar_project_ordering;
        let options = dropdown_menu(
            div()
                .id("sidebar-options")
                .w(px(20.0))
                .h(px(20.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .when(menu_open, |element| element.bg(theme.overlay_strong))
                .hover(|element| element.bg(theme.overlay))
                .tooltip(Tooltip::text(tr!("sidebar.options")))
                .child(icon("icons/ellipsis.svg", 14.0, theme.text_secondary)),
            "sidebar-options-menu",
            &menu,
            MenuAlign::BelowLeft,
            move |_| {
                let new_project_weak = weak.clone();
                let grouping_weak = weak.clone();
                let ordering_weak = weak.clone();
                let project_order_item = (grouping == SidebarGrouping::Project).then(|| {
                    let recent_weak = weak.clone();
                    let manual_weak = weak.clone();
                    MenuItem::submenu_with_value(
                        tr!("sidebar.project_order"),
                        sidebar_project_ordering_label(project_ordering),
                        move |_| {
                            let recent_weak = recent_weak.clone();
                            let manual_weak = manual_weak.clone();
                            vec![
                                MenuItem::new(tr!("sidebar.project_order_recent"), move |_, cx| {
                                    let _ = recent_weak.update(cx, |this, cx| {
                                        this.set_sidebar_project_ordering(
                                            SidebarProjectOrdering::Recent,
                                            cx,
                                        );
                                    });
                                })
                                .selected(project_ordering == SidebarProjectOrdering::Recent),
                                MenuItem::new(tr!("sidebar.project_order_manual"), move |_, cx| {
                                    let _ = manual_weak.update(cx, |this, cx| {
                                        this.set_sidebar_project_ordering(
                                            SidebarProjectOrdering::Manual,
                                            cx,
                                        );
                                    });
                                })
                                .selected(project_ordering == SidebarProjectOrdering::Manual),
                            ]
                        },
                    )
                });
                let mut items = vec![
                    MenuItem::new(tr!("project.new_project"), move |_, cx| {
                        let _ = new_project_weak.update(cx, |this, cx| {
                            this.add_project(cx);
                        });
                    })
                    .shortcut_action(&NewProject),
                    MenuItem::Separator,
                    MenuItem::submenu_with_value(
                        tr!("sidebar.grouping"),
                        sidebar_grouping_label(grouping),
                        move |_| {
                            let project_weak = grouping_weak.clone();
                            let date_weak = grouping_weak.clone();
                            vec![
                                MenuItem::new(tr!("sidebar.grouping_project"), move |_, cx| {
                                    let _ = project_weak.update(cx, |this, cx| {
                                        this.set_sidebar_grouping(SidebarGrouping::Project, cx);
                                    });
                                })
                                .selected(grouping == SidebarGrouping::Project),
                                MenuItem::new(tr!("sidebar.grouping_date"), move |_, cx| {
                                    let _ = date_weak.update(cx, |this, cx| {
                                        this.set_sidebar_grouping(SidebarGrouping::Date, cx);
                                    });
                                })
                                .selected(grouping == SidebarGrouping::Date),
                            ]
                        },
                    ),
                ];
                if let Some(project_order_item) = project_order_item {
                    items.push(project_order_item);
                }
                items.push(MenuItem::submenu_with_value(
                    tr!("sidebar.ordering"),
                    sidebar_ordering_label(ordering),
                    move |_| {
                        let updated_weak = ordering_weak.clone();
                        let created_weak = ordering_weak.clone();
                        vec![
                            MenuItem::new(tr!("sidebar.ordering_last_updated"), move |_, cx| {
                                let _ = updated_weak.update(cx, |this, cx| {
                                    this.set_sidebar_ordering(SidebarOrdering::LastUpdated, cx);
                                });
                            })
                            .selected(ordering == SidebarOrdering::LastUpdated),
                            MenuItem::new(tr!("sidebar.ordering_last_created"), move |_, cx| {
                                let _ = created_weak.update(cx, |this, cx| {
                                    this.set_sidebar_ordering(SidebarOrdering::LastCreated, cx);
                                });
                            })
                            .selected(ordering == SidebarOrdering::LastCreated),
                        ]
                    },
                ));
                items
            },
        );

        div().flex().items_center().gap(px(2.0)).child(options)
    }

    fn render_sidebar_action_row(
        &self,
        id: &'static str,
        icon_path: &'static str,
        label: String,
        selected: bool,
        shortcut_hint: ShortcutHint,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let group_name = SharedString::from(format!("{id}-shortcut"));
        let shortcut = shortcut_hint.resolve(window, cx);
        div()
            .id(id)
            .group(group_name.clone())
            .tab_index(0)
            .w_full()
            .h(px(SIDEBAR_ACTION_ROW_HEIGHT))
            .flex_none()
            .px(px(4.0 + SIDEBAR_ROW_HIGHLIGHT_OUTSET))
            .rounded(px(9.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_default()
            .sidebar_selection(&theme, selected, false)
            .child(
                div()
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icon_path, 16.0, theme.text_secondary)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .ui_text(TextRole::Action)
                    .text_color(theme.text_secondary)
                    .child(label),
            )
            .when_some(shortcut, |element, shortcut| {
                element.child(
                    div()
                        .flex_none()
                        .invisible()
                        .group_hover(group_name.clone(), |element| element.visible())
                        .pr(px(4.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(shortcut),
                )
            })
    }

    /// The focused project's banner above "New task" — accent-loud so the
    /// active filter is never hidden state. It is itself the dismiss
    /// control: click or Enter/Space unfocuses.
    fn render_sidebar_focused_project(
        &self,
        project: &Project,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("sidebar-focused-project")
            .tab_index(0)
            .w_full()
            .h(px(SIDEBAR_ACTION_ROW_HEIGHT))
            .flex_none()
            .mb(px(SIDEBAR_ACTION_ROW_GAP))
            .px(px(4.0 + SIDEBAR_ROW_HIGHLIGHT_OUTSET))
            .rounded(px(9.0))
            .bg(theme.accent)
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_default()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|element| element.bg(theme.accent.opacity(0.85)))
            .child(
                div()
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/target.svg", 16.0, theme.on_inverse)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(sp(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.on_inverse)
                    .child(project.display_name()),
            )
            .child(
                div()
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/x.svg", 14.0, theme.on_inverse)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.unfocus_project(cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.unfocus_project(cx);
                    cx.stop_propagation();
                }
            }))
    }

    fn render_sidebar_new_session(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        self.render_sidebar_action_row(
            "sidebar-new-session",
            "icons/compose.svg",
            tr!("menu.new_task"),
            false,
            // ⌘N is registered to the project switcher, which propagates the
            // chord here when no draft can take it.
            ShortcutHint::action(&NewSession).shadowed_by(&SwitchProjectForward),
            window,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.new_session_action(&NewSession, window, cx);
        }))
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.new_session_action(&NewSession, window, cx);
                cx.stop_propagation();
            }
        }))
    }

    fn render_sidebar_search(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let search = self
            .render_sidebar_action_row(
                "sidebar-search",
                "icons/search.svg",
                tr!("sidebar.search"),
                false,
                ShortcutHint::action(&ToggleCommandPalette),
                window,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_command_palette_action(&ToggleCommandPalette, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.toggle_command_palette_action(&ToggleCommandPalette, window, cx);
                    cx.stop_propagation();
                }
            }));
        div()
            .w_full()
            .h(px(SIDEBAR_ACTION_ROW_HEIGHT + SIDEBAR_ACTION_ROW_GAP))
            .pt(px(SIDEBAR_ACTION_ROW_GAP))
            .flex_none()
            .child(search)
    }

    /// The "Projects" action row under Search — opens the page that replaces
    /// the old per-project GitHub entry.
    fn render_sidebar_projects(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let open = self.projects_page.is_some();
        let row = self
            .render_sidebar_action_row(
                "sidebar-projects",
                "icons/projects.svg",
                tr!("sidebar.projects"),
                open,
                ShortcutHint::action(&ToggleProjectsPage),
                window,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                if this.projects_page.is_some() {
                    this.close_projects_page(cx);
                } else {
                    this.open_projects_page(None, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if this.projects_page.is_some() {
                        this.close_projects_page(cx);
                    } else {
                        this.open_projects_page(None, window, cx);
                    }
                    cx.stop_propagation();
                }
            }));
        div()
            .w_full()
            .h(px(SIDEBAR_ACTION_ROW_HEIGHT + SIDEBAR_ACTION_ROW_GAP))
            .pt(px(SIDEBAR_ACTION_ROW_GAP))
            .flex_none()
            .child(row)
    }

    /// The Automations page's footer button, alongside Settings and Keybindings.
    fn render_sidebar_automations(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("sidebar-automations")
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .w(px(26.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .when(self.automations_page, |element| {
                element.bg(theme.sidebar_item_background)
            })
            .hover(|element| element.bg(theme.overlay))
            .tooltip(Tooltip::text_with_action(
                tr!("sidebar.automations"),
                &ToggleAutomationsPage,
            ))
            .child(icon("icons/automations.svg", 14.0, theme.text_tertiary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_automations_page_action(&ToggleAutomationsPage, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    this.toggle_automations_page_action(&ToggleAutomationsPage, window, cx);
                    cx.stop_propagation();
                }
            }))
    }

    /// The notification inbox's entry — same action-row contract as
    /// Projects, plus the unread count pill GitHub's bell wears.
    fn render_sidebar_inbox(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let open = self.notifications.open;
        let unread = self.notifications.unread_count();
        let row = self
            .render_sidebar_action_row(
                "sidebar-inbox",
                "icons/inbox-sidebar.svg",
                tr!("sidebar.inbox"),
                open,
                ShortcutHint::action(&ToggleInboxPage),
                window,
                cx,
            )
            .when(unread > 0, |element| {
                element.child(
                    div()
                        .flex_none()
                        .h(px(17.0))
                        .min_w(px(17.0))
                        .px(px(4.0))
                        .rounded_full()
                        .bg(theme.info)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(sp(10.5))
                        .text_color(theme.on_inverse)
                        .child(unread.to_string()),
                )
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.notifications.open {
                    this.close_inbox(cx);
                } else {
                    this.open_inbox(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if this.notifications.open {
                        this.close_inbox(cx);
                    } else {
                        this.open_inbox(window, cx);
                    }
                    cx.stop_propagation();
                }
            }));
        div()
            .w_full()
            .h(px(SIDEBAR_ACTION_ROW_HEIGHT + SIDEBAR_ACTION_ROW_GAP))
            .pt(px(SIDEBAR_ACTION_ROW_GAP))
            .flex_none()
            .child(row)
    }

    fn start_available_update(&mut self, cx: &mut Context<Self>) {
        if self.updater_status != crate::updater::UpdateStatus::Available {
            return;
        }
        let started = cx
            .try_global::<crate::updater::UpdaterState>()
            .and_then(|state| state.0.as_ref())
            .is_some_and(|updater| updater.install_available_update());
        if started {
            self.updater_status = crate::updater::UpdateStatus::Updating;
            self.reset_updater_button_animation();
            self.analytics
                .track(crate::analytics::Event::UpdateResolved {
                    outcome: "accepted",
                });
            cx.notify();
        }
    }

    fn render_updater_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.updater_status;
        if status == crate::updater::UpdateStatus::Idle {
            return None;
        }

        let theme = Theme::current(cx);
        let foreground = rgb(0xFFFFFF).into();
        let available = status == crate::updater::UpdateStatus::Available;
        let button = div()
            .id("sidebar-update")
            .track_focus(&self.updater_button_focus)
            .when(available, |button| button.tab_index(0))
            .w(px(UPDATER_BUTTON_COLLAPSED_WIDTH))
            .h(px(20.0))
            .flex_none()
            .overflow_hidden()
            .rounded_full()
            .relative()
            .cursor_default()
            .bg(theme.gauge)
            .text_color(foreground)
            .text_size(sp(12.5))
            .font_weight(FontWeight::MEDIUM)
            .when(available, |button| {
                button
                    .hover(|style| style.opacity(0.92))
                    .focus_visible(|style| style.bg(gpui::white().opacity(0.2)))
                    .active(|style| style.opacity(0.8))
                    .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                        this.set_updater_button_hovered(*hovering, cx);
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_available_update(cx);
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.start_available_update(cx);
                            cx.stop_propagation();
                        }
                    }))
            });

        if !available {
            let indicator = motion::spin_slow(icon("icons/loader-circle.svg", 14.0, foreground));
            return Some(
                button
                    .tooltip(Tooltip::text(tr!("updater.updating")))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(indicator),
                    )
                    .into_any_element(),
            );
        }

        let label: SharedString = tr_cow!("updater.update").into();
        let animation_generation = self.updater_button_animation_generation;
        if animation_generation == 0 {
            return Some(
                button
                    .child(updater_button_available_content(foreground, label, 0.0))
                    .into_any_element(),
            );
        }

        let from_width = self.updater_button_animation_from_width;
        let from_reveal = self.updater_button_animation_from_reveal;
        let target_width = if self.updater_button_expanded() {
            UPDATER_BUTTON_EXPANDED_WIDTH
        } else {
            UPDATER_BUTTON_COLLAPSED_WIDTH
        };
        let target_reveal = if self.updater_button_expanded() {
            1.0
        } else {
            0.0
        };
        let current_width = self.updater_button_width.clone();
        let current_reveal = self.updater_button_label_reveal.clone();

        Some(
            button
                .with_animation(
                    SharedString::from(format!("sidebar-updater-expand-{animation_generation}")),
                    Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                    move |button, delta| {
                        let width = from_width + (target_width - from_width) * delta;
                        let reveal = from_reveal + (target_reveal - from_reveal) * delta;
                        current_width.set(width);
                        current_reveal.set(reveal);
                        button.w(px(width)).child(updater_button_available_content(
                            foreground,
                            label.clone(),
                            reveal,
                        ))
                    },
                )
                .into_any_element(),
        )
    }

    /// The resting dock hint the footer shows while the experimental dock
    /// is on: a cluster of mini orbs marking the spot where hovering the
    /// bottom strip raises the real thing. Each orb stacks a
    /// theme-colored circle (the Sketch "Change to color to match theme"
    /// layer — the dock's composer surface) under the exported gradient
    /// art and a glyph recolored to the body text, matching the dock
    /// buttons; orbs layer in tile order so the right stack covers the
    /// middle and the middle the left, as authored.
    fn render_dock_indicator(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let orb_shadow = vec![gpui::BoxShadow {
            color: gpui::black().opacity(0.196).into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(1.0),
            spread_radius: px(0.0),
            inset: false,
        }];
        let mut cluster = div()
            .absolute()
            .left(px(DOCK_IND_LEFT))
            .top(px(DOCK_IND_TOP))
            .w(px(DOCK_IND_WIDTH))
            .h(px(DOCK_IND_HEIGHT));
        for index in 0..3 {
            let (circle_x, circle_y) = DOCK_IND_CIRCLES[index];
            let (orb_path, orb_size, orb_x, orb_y) = DOCK_IND_ORBS[index];
            let (glyph_path, glyph_w, glyph_h, glyph_x, glyph_y) = DOCK_IND_GLYPHS[index];
            let glyph = match dock_glyph_image(glyph_path, theme.text, cx) {
                Some(image) => img(image),
                None => img(glyph_path),
            };
            cluster = cluster
                .child(
                    div()
                        .absolute()
                        .left(px(circle_x))
                        .top(px(circle_y))
                        .size(px(DOCK_IND_ORB))
                        .rounded_full()
                        .bg(theme.composer)
                        .shadow(orb_shadow.clone()),
                )
                .child(
                    img(orb_path)
                        .absolute()
                        .left(px(orb_x))
                        .top(px(orb_y))
                        .size(px(orb_size)),
                )
                .child(
                    glyph
                        .absolute()
                        .left(px(glyph_x))
                        .top(px(glyph_y))
                        .w(px(glyph_w))
                        .h(px(glyph_h)),
                );
        }
        div()
            .relative()
            .w(px(DOCK_IND_LEFT + DOCK_IND_WIDTH))
            .h_full()
            .child(cluster)
            .when_some(self.render_dock_prewarm(&theme, cx), |outer, warm| {
                outer.child(warm)
            })
    }

    /// An invisible mount of every image the dock paints, so the first raise
    /// renders instantly instead of popping each asset in as it decodes.
    /// `img()` resolves through GPUI's app-level asset cache, so the frames
    /// these zero-size children kick off on the background executor are the
    /// same ones the real render hits — and decoded entries are never
    /// evicted, so the mount only re-runs when the glyph fill changes: once
    /// at startup, and again on the repaint a theme switch already
    /// schedules.
    fn render_dock_prewarm(&self, theme: &Theme, cx: &App) -> Option<Div> {
        let fill = dock_glyph_fill(theme.text);
        if self.sidebar_dock_prewarm_fill.borrow().as_deref() == Some(fill.as_str()) {
            return None;
        }
        *self.sidebar_dock_prewarm_fill.borrow_mut() = Some(fill);
        let glyph = |path: &'static str| match dock_glyph_image(path, theme.text, cx) {
            Some(image) => img(image),
            None => img(path),
        };
        let mut warm = div()
            .absolute()
            .size_0()
            .overflow_hidden()
            .child(img("images/dock-button-bkg.webp"));
        for (orb_path, ..) in DOCK_IND_ORBS {
            warm = warm.child(img(orb_path));
        }
        for (glyph_path, ..) in DOCK_IND_GLYPHS {
            warm = warm.child(glyph(glyph_path));
        }
        for item in SidebarDockItem::ALL {
            warm = warm.child(glyph(item.glyph_path()));
        }
        Some(warm)
    }

    fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let dock_enabled = self.state.sidebar_dock_enabled;
        div()
            .id("sidebar-footer")
            .flex_none()
            .h(px(SIDEBAR_FOOTER_HEIGHT))
            .px(px(10.0))
            .flex()
            .items_center()
            .when(dock_enabled, |footer| {
                footer.child(self.render_dock_indicator(cx))
            })
            .when(!dock_enabled, |footer| {
                footer
                    .child(
                        div()
                            .id("open-settings")
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex_none()
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_default()
                            .hover(|element| element.bg(theme.overlay))
                            .tooltip(Tooltip::text_with_action(
                                tr_cow!("common.settings"),
                                &OpenSettings,
                            ))
                            .child(icon("icons/settings.svg", 14.0, theme.text_tertiary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_action(&OpenSettings, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("open-shortcuts")
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex_none()
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_default()
                            .hover(|element| element.bg(theme.overlay))
                            .tooltip(Tooltip::text(tr!("shortcuts.title")))
                            .child(icon("icons/keyboard.svg", 14.0, theme.text_tertiary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_shortcuts(window, cx);
                            }))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                if !event.keystroke.modifiers.modified()
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    this.open_shortcuts(window, cx);
                                    cx.stop_propagation();
                                }
                            })),
                    )
            })
            .when(self.state.automations_enabled, |footer| {
                footer.child(self.render_sidebar_automations(cx))
            })
            .when_some(self.render_transfer_indicator(cx), |footer, ring| {
                footer.child(ring)
            })
            .child(div().flex_1())
            .when_some(self.render_updater_button(cx), |footer, button| {
                footer.child(button)
            })
    }

    /// The quick-action dock that rises above the footer while the sidebar's
    /// bottom strip is hovered. It mounts in the window's root layer rather
    /// than inside the sidebar, so the pane's clip and the surfaces beside
    /// it can never cut it off — it anchors to the window's bottom-left and
    /// drops off the bottom edge to hide. It keeps its own hover state so
    /// the pointer can cross from the footer onto it without flicker — and
    /// so it survives the sidebar swap when a button opens the settings page.
    pub(super) fn render_sidebar_dock(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Experimental — the dock never mounts while its opt-in is off.
        if !self.state.sidebar_dock_enabled {
            return None;
        }
        // The hover flags gate *wanted* visibility; the slide gate is the
        // motion state, so the dock stays mounted while it drops back off
        // the window's bottom edge. Requesting the next frame here notifies
        // only the view being rendered — the sidebar pane or the settings
        // root — not the whole window.
        let raised = self.sidebar_dock_zone_hovered || self.sidebar_dock_hovered;
        if cx.reduce_motion() {
            self.sidebar_dock_motion.set(if raised {
                SidebarDockMotion::Shown
            } else {
                SidebarDockMotion::Hidden
            });
        }
        let bottom = match self.sidebar_dock_motion.get() {
            SidebarDockMotion::Hidden => {
                if !raised {
                    return None;
                }
                self.sidebar_dock_motion.set(SidebarDockMotion::Moving {
                    progress: 0.0,
                    last_frame: Instant::now(),
                });
                window.request_animation_frame();
                DOCK_BOTTOM_INSET - DOCK_HIDDEN_DEPTH
            }
            SidebarDockMotion::Shown => {
                if !raised {
                    self.sidebar_dock_motion.set(SidebarDockMotion::Moving {
                        progress: 1.0,
                        last_frame: Instant::now(),
                    });
                    window.request_animation_frame();
                }
                DOCK_BOTTOM_INSET
            }
            SidebarDockMotion::Moving {
                progress,
                last_frame,
            } => {
                let now = Instant::now();
                let step = now.duration_since(last_frame).as_secs_f32()
                    / if raised { DOCK_RISE } else { DOCK_DROP }.as_secs_f32();
                let progress = if raised {
                    progress + step
                } else {
                    progress - step
                }
                .clamp(0.0, 1.0);
                if progress >= 1.0 && raised {
                    self.sidebar_dock_motion.set(SidebarDockMotion::Shown);
                    DOCK_BOTTOM_INSET
                } else if progress <= 0.0 && !raised {
                    self.sidebar_dock_motion.set(SidebarDockMotion::Hidden);
                    return None;
                } else {
                    self.sidebar_dock_motion.set(SidebarDockMotion::Moving {
                        progress,
                        last_frame: now,
                    });
                    window.request_animation_frame();
                    // The same ease-out-quint curve serves both ways: rising
                    // it decelerates into place; falling it accelerates off
                    // the edge, and a mid-flight reversal stays continuous.
                    DOCK_BOTTOM_INSET - DOCK_HIDDEN_DEPTH * (1.0 - ease_out_quint()(progress))
                }
            }
        };
        let theme = Theme::current(cx);
        let mut items = vec![
            SidebarDockItem::Inbox,
            SidebarDockItem::Archive,
            SidebarDockItem::Shortcuts,
            SidebarDockItem::Settings,
        ];
        if self.state.friends_enabled {
            items.insert(0, SidebarDockItem::Friends);
        }
        // The magnification bump is anchored to each button's *resting*
        // center — the real centers reflow as diameters change, and a moving
        // field would chase its own tail. Its strength rides the slide's
        // eased progress, and `mouse_x` keeps its last tracked position
        // through the drop, so the buttons shrink around a frozen bump as
        // the dock falls — and grow back in with it — instead of snapping
        // to rest the instant the pointer leaves.
        let mouse_x = self.sidebar_dock_mouse_x;
        let bump = match self.sidebar_dock_motion.get() {
            SidebarDockMotion::Moving { progress, .. } => ease_out_quint()(progress),
            _ => 1.0,
        };
        let rest_pitch = DOCK_ITEM_REST + DOCK_ITEM_GAP;
        let diameter_at = |index: usize| -> f32 {
            let Some(mouse_x) = mouse_x else {
                return DOCK_ITEM_REST;
            };
            let center = DOCK_LEFT_INSET + index as f32 * rest_pitch + DOCK_ITEM_REST * 0.5;
            let distance = (mouse_x - center).abs();
            if distance >= DOCK_MAGNIFY_RADIUS {
                return DOCK_ITEM_REST;
            }
            let influence =
                (1.0 + (std::f32::consts::PI * distance / DOCK_MAGNIFY_RADIUS).cos()) * 0.5;
            DOCK_ITEM_REST + (DOCK_ITEM_PEAK - DOCK_ITEM_REST) * influence * bump
        };
        // Sketch "Dock": the buttons overlap the bar that raised them — their
        // bottoms land 3.5px above the window's bottom edge, and the row is
        // anchored 4.5px off its leading edge. Occluding keeps clicks on the
        // buttons (and the gaps between them) from leaking to the hitboxes
        // they cover.
        Some(
            div()
                .id("sidebar-dock")
                .absolute()
                .bottom(px(bottom))
                .left(px(DOCK_LEFT_INSET))
                .occlude()
                .flex()
                .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                    // Keyboard modality reports every hitbox as unhovered even
                    // with the pointer still on it — that isn't a hover-off.
                    if !*hovered && window.last_input_was_keyboard() {
                        return;
                    }
                    this.sidebar_dock_hovered = *hovered;
                    if !*hovered {
                        this.sidebar_dock_hover_item = None;
                    }
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    let mouse_x = f32::from(event.position.x);
                    if this.sidebar_dock_mouse_x != Some(mouse_x) {
                        this.sidebar_dock_mouse_x = Some(mouse_x);
                        cx.notify();
                    }
                }))
                // A cursor leaving the window through the dock leaves the
                // peek overlay's stale-position footprint check held — the
                // exit has to come from the dock's own hitbox here.
                .on_mouse_exit(cx.listener(|this, _, _, cx| {
                    this.sidebar_peek_window_exit(cx);
                }))
                .child(div().flex().items_end().gap(px(DOCK_ITEM_GAP)).children(
                    items.iter().enumerate().map(|(index, item)| {
                        self.render_sidebar_dock_item(*item, diameter_at(index), &theme, cx)
                    }),
                ))
                .into_any_element(),
        )
    }

    /// Whether the risen dock owns the pointer's position. The dock mounts
    /// in the window's root layer and occludes, so a hover probe beneath it
    /// — the sidebar peek overlay's exit probe — reads a pointer resting on
    /// the dock as having left. Checking the dock's footprint directly keeps
    /// that from firing a false exit.
    pub(super) fn sidebar_dock_covers_pointer(&self, window: &Window) -> bool {
        if !self.state.sidebar_dock_enabled
            || matches!(self.sidebar_dock_motion.get(), SidebarDockMotion::Hidden)
        {
            return false;
        }
        let items = 4 + usize::from(self.state.friends_enabled);
        let right = DOCK_LEFT_INSET + items as f32 * (DOCK_ITEM_REST + DOCK_ITEM_GAP);
        let top = f32::from(window.viewport_size().height) - DOCK_STRIP_HEIGHT;
        let position = window.mouse_position();
        f32::from(position.x) <= right && f32::from(position.y) >= top
    }

    #[track_caller]
    fn render_sidebar_dock_item(
        &self,
        item: SidebarDockItem,
        diameter: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Each glyph keeps its Sketch proportion against the button: the SVGs
        // were exported at 2x, and the render size is the authored pixel
        // dimensions — half that left the glyphs undersized once the buttons
        // doubled.
        let (id, label, glyph_size) = match item {
            SidebarDockItem::Friends => {
                ("friends", tr!("settings.friends"), size(px(46.0), px(47.0)))
            }
            SidebarDockItem::Inbox => ("inbox", tr!("sidebar.inbox"), size(px(42.0), px(42.0))),
            SidebarDockItem::Archive => (
                "archive",
                tr!("settings.archived"),
                size(px(46.0), px(46.0)),
            ),
            SidebarDockItem::Shortcuts => (
                "shortcuts",
                tr!("shortcuts.title"),
                size(px(48.0), px(48.0)),
            ),
            SidebarDockItem::Settings => {
                ("settings", tr!("common.settings"), size(px(48.0), px(48.0)))
            }
        };
        let path = item.glyph_path();
        let hovered = self.sidebar_dock_hover_item == Some(item);
        // The Sketch "Dock" whites now track the theme: the buttons and their
        // hover labels take the composer surface, the glyphs the body text.
        let pill_surface = theme.composer;
        let surface_border = theme.border_subtle;
        let surface_shadow = vec![gpui::BoxShadow {
            color: rgb(0xDAEAFF).into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        }];
        let glyph = theme.text;
        div()
            .id(SharedString::from(format!("sidebar-dock-{id}")))
            .tab_index(0)
            .flex()
            .flex_col()
            .items_center()
            .w(px(diameter))
            .cursor_default()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.sidebar_dock_hover_item = Some(item);
                } else if this.sidebar_dock_hover_item == Some(item) {
                    this.sidebar_dock_hover_item = None;
                }
                cx.notify();
            }))
            .child(div().h(px(DOCK_LABEL_HEIGHT)).flex().when(hovered, |slot| {
                slot.child(
                    div()
                        .h(px(17.5))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(pill_surface)
                        .border(hairline())
                        .border_color(surface_border)
                        .shadow(surface_shadow.clone())
                        .flex()
                        .items_center()
                        .text_size(sp(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(glyph)
                        .child(label),
                )
            }))
            .child(
                div()
                    .size(px(diameter))
                    .rounded_full()
                    .bg(theme.composer)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img("images/dock-button-bkg.webp")
                            .absolute()
                            .inset_0()
                            .size_full(),
                    )
                    // The recolored SVG keeps its blur-filtered shadows;
                    // icon() would flatten it to a tinted alpha mask.
                    .child(
                        match dock_glyph_image(path, theme.text, cx) {
                            Some(image) => img(image),
                            None => img(path),
                        }
                        .w(glyph_size.width * (diameter / DOCK_ITEM_PEAK))
                        .h(glyph_size.height * (diameter / DOCK_ITEM_PEAK))
                        .flex_none(),
                    ),
            )
            .focus_visible(|style| style.rounded(px(12.0)).bg(theme.focus_highlight()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_sidebar_dock_item(item, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    this.activate_sidebar_dock_item(item, window, cx);
                    cx.stop_propagation();
                }
            }))
    }

    fn activate_sidebar_dock_item(
        &mut self,
        item: SidebarDockItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            SidebarDockItem::Friends => self.open_settings_page(SettingsPage::Friends, window, cx),
            SidebarDockItem::Inbox => {
                if self.notifications.open {
                    self.close_inbox(cx);
                } else {
                    self.open_inbox(window, cx);
                }
            }
            SidebarDockItem::Archive => self.open_settings_page(SettingsPage::Archived, window, cx),
            SidebarDockItem::Shortcuts => self.open_shortcuts(window, cx),
            SidebarDockItem::Settings => self.open_settings_action(&OpenSettings, window, cx),
        }
    }

    /// The footer keyboard button opens the keybindings manager.
    fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_keybindings_page(window, cx);
    }

    /// Aggregate in-flight friend transfers into one footer ring beside the
    /// shortcuts button — hidden when idle. The arc tracks summed bytes when
    /// offers declared a size; until then a spinning loader carries the
    /// state. Activating it lands on Settings → Friends.
    fn render_transfer_indicator(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.state.friends_enabled {
            return None;
        }
        let active = self
            .friends_state
            .transfers
            .iter()
            .filter(|t| {
                matches!(
                    t.status,
                    TransferStatus::Pending | TransferStatus::Transferring
                )
            })
            .collect::<Vec<_>>();
        if active.is_empty() {
            return None;
        }
        let theme = Theme::current(cx);
        let total: u64 = active.iter().map(|t| t.bytes_total).sum();
        let done: u64 = active.iter().map(|t| t.bytes_done).sum();
        let percent = (total > 0).then_some(done as f64 * 100.0 / total as f64);
        let glyph: AnyElement = match percent {
            Some(percent) => {
                progress_ring(Some(percent), theme.border_strong, theme.accent).into_any_element()
            }
            None => motion::spin_slow(icon("icons/loader-circle.svg", 13.0, theme.accent)),
        };
        let count = active.len();
        Some(
            div()
                .id("transfer-progress")
                .tab_index(0)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .w(px(26.0))
                .h(px(26.0))
                .flex_none()
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .hover(|element| element.bg(theme.overlay))
                .tooltip(Tooltip::text(tr!(
                    "friends.transfers_active",
                    count = count
                )))
                .child(glyph)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_page(SettingsPage::Friends, window, cx);
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        this.open_settings_page(SettingsPage::Friends, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .into_any_element(),
        )
    }

    /// Resolve every ordinary local project's branch in one background pass.
    /// The render path only computes an allocation-free source fingerprint;
    /// collection building and daemon requests happen once when that moves.
    fn ensure_sidebar_branch_labels(&self, cx: &mut Context<Self>) {
        if self.state.sidebar_grouping != SidebarGrouping::Project {
            return;
        }
        // Keep the active fingerprint until this pass finishes. Completion
        // repaints so changes during the scan become one follow-up pass.
        if self.sidebar_branch_scan_in_flight.get() {
            return;
        }

        let mut fingerprint = 0xb4a7_c4e5_51de_ba11;
        for session in &self.state.sessions {
            if session.has_started() && matches!(&session.workspace, SessionWorkspace::Local) {
                fingerprint = mix_uuid(fingerprint, session.id);
                fingerprint = mix_uuid(fingerprint, session.project_id);
            }
        }
        for project in &self.state.projects {
            fingerprint = mix_uuid(fingerprint, project.id);
        }
        if self.sidebar_branch_scan_fingerprint.get() == Some(fingerprint) {
            return;
        }
        self.sidebar_branch_scan_fingerprint.set(Some(fingerprint));
        let generation = self.sidebar_branch_scan_generation.get().wrapping_add(1);
        self.sidebar_branch_scan_generation.set(generation);

        // Each daemon scans its own project paths; a host that is down keeps
        // its last-known labels until it answers again.
        let active_project_ids = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                session.has_started() && matches!(&session.workspace, SessionWorkspace::Local)
            })
            .map(|session| session.project_id)
            .collect::<HashSet<_>>();
        let projectless_root = crate::projectless::workspace_root();
        let mut by_owner: HashMap<waku_client::DaemonKey, Vec<PathBuf>> = HashMap::new();
        let mut all_paths = HashSet::new();
        for project in &self.state.projects {
            if !active_project_ids.contains(&project.id)
                || sidebar_project_is_projectless(project, projectless_root.as_deref())
            {
                continue;
            }
            by_owner
                .entry(self.project_host(project.id))
                .or_default()
                .push(project.path.clone());
            all_paths.insert(project.path.clone());
        }
        if all_paths.is_empty() {
            self.sidebar_branch_labels.borrow_mut().clear();
            return;
        }

        // (online supervisors, their paths, paths owned by offline remotes)
        let mut scans = Vec::new();
        let mut offline = HashSet::new();
        for (owner, paths) in by_owner {
            match self.daemons.supervisor(owner) {
                Some(supervisor) => scans.push((supervisor, paths)),
                None => offline.extend(paths),
            }
        }
        self.sidebar_branch_scan_in_flight.set(true);
        cx.spawn(async move |waku, cx| {
            let labels = cx
                .background_executor()
                .spawn(async move {
                    let mut labels = HashMap::new();
                    for (supervisor, paths) in scans {
                        let workspace = waku_client::WorkspaceClient::new(supervisor.client());
                        for path in paths {
                            let branch = match workspace.request(
                                waku_client::WorkspaceOperation::InspectBranchMetadata {
                                    cwd: path.clone(),
                                    identity_only: true,
                                },
                            ) {
                                Ok(waku_client::WorkspaceResult::BranchMetadata {
                                    snapshot: Some(snapshot),
                                }) => snapshot.display_branch().map(str::to_owned),
                                _ => None,
                            };
                            if let Some(branch) = branch {
                                labels.insert(path, branch);
                            }
                        }
                    }
                    labels
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.sidebar_branch_scan_in_flight.set(false);
                cx.notify();
                if waku.sidebar_branch_scan_generation.get() != generation {
                    return;
                }
                let mut merged = waku.sidebar_branch_labels.borrow().clone();
                merged.retain(|path, _| offline.contains(path));
                merged.extend(
                    labels
                        .into_iter()
                        .map(|(path, branch)| (path, SharedString::from(branch))),
                );
                *waku.sidebar_branch_labels.borrow_mut() = merged;
            });
        })
        .detach();
    }

    pub(super) fn cache_sidebar_branch_label(&self, path: &Path, branch: Option<&str>) {
        let mut labels = self.sidebar_branch_labels.borrow_mut();
        if let Some(branch) = branch.filter(|branch| !branch.is_empty()) {
            labels.insert(path.to_path_buf(), SharedString::from(branch.to_owned()));
        } else {
            labels.remove(path);
        }
    }

    /// Invalidate only the affected checkout. Hidden rows are refreshed when
    /// they are rendered again; a turn must never enqueue all session history.
    pub(super) fn invalidate_sidebar_git_scans(&self, owner: waku_client::DaemonKey, path: &Path) {
        self.sidebar_branch_scan_fingerprint.set(None);
        self.sidebar_branch_scan_generation
            .set(self.sidebar_branch_scan_generation.get().wrapping_add(1));
        self.sidebar_checkout_refresh
            .borrow_mut()
            .invalidate(owner, path, Instant::now());
    }

    /// A virtualized row supplies demand; this method only touches memory and
    /// schedules background work. At most two checkout requests run at once.
    fn sidebar_checkout_status_for(
        &self,
        session: &AgentSession,
        cx: &mut Context<Self>,
    ) -> Option<crate::git_commit::CheckoutStatus> {
        if !session.has_started() {
            return None;
        }
        let path = self.workspace_path_for_session(session)?;
        let key = super::checkout_status::CheckoutKey {
            owner: self.session_host(session.id),
            path: path.to_path_buf(),
            base: match &session.workspace {
                SessionWorkspace::Worktree { base_branch, .. } => base_branch.clone(),
                _ => None,
            },
        };
        let previous = self.sidebar_checkout_refresh.borrow().peek(&key);
        if session.archived_at.is_some() {
            return previous;
        }
        let Some(supervisor) = self.daemons.supervisor(key.owner) else {
            return previous;
        };
        let Some(generation) = self
            .sidebar_checkout_refresh
            .borrow_mut()
            .claim(&key, Instant::now())
        else {
            return previous;
        };
        let demand = self.sidebar_checkout_refresh.borrow_mut().take_metrics();
        cx.spawn(async move |waku, cx| {
            let fetch_key = key.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let started = Instant::now();
                    let workspace = waku_client::WorkspaceClient::new(supervisor.client());
                    let response =
                        workspace.request(waku_client::WorkspaceOperation::InspectCheckoutStatus {
                            cwd: fetch_key.path,
                            base: fetch_key.base,
                        });
                    let timeout = response.as_ref().err().is_some_and(|error| {
                        let message = error.to_string().to_ascii_lowercase();
                        message.contains("timed out") || message.contains("deadline")
                    });
                    let result = match response {
                        Ok(waku_client::WorkspaceResult::CheckoutStatus { status }) => Ok(status),
                        _ => Err(()),
                    };
                    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    crate::diagnostics::record_sidebar_checkout_scan(
                        crate::diagnostics::SidebarCheckoutScanMetrics {
                            duration_ms: elapsed,
                            checkout_count: 1,
                            owner_count: 1,
                            offline_count: 0,
                            request_count: 1,
                            result_count: usize::from(matches!(result, Ok(Some(_)))),
                            failed_count: usize::from(result.is_err()),
                            empty_count: usize::from(matches!(result, Ok(None))),
                            timeout_count: usize::from(timeout),
                            request_total_ms: elapsed,
                            request_max_ms: elapsed,
                            cached_count: demand.cached,
                            deferred_count: demand.deferred,
                            retry_count: demand.retries,
                        },
                    );
                    result
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.sidebar_checkout_refresh.borrow_mut().finish(
                    &key,
                    generation,
                    result,
                    Instant::now(),
                );
                cx.notify();
            });
        })
        .detach();
        previous
    }

    /// Resolves each started session's pull requests on a background executor
    /// through the daemon, so a sidebar frame only ever reads
    /// `sidebar_pull_requests`. The fingerprint covers the inputs the scan
    /// uses — the session set, their workspaces and branches, and status
    /// transitions, since a finishing turn is the moment an agent's `gh pr
    /// create` lands — plus a slow time bucket that catches host-side changes
    /// (a review, a merge) no session event can see.
    fn ensure_sidebar_pull_requests(&self, cx: &mut Context<Self>) {
        const RESCAN_BUCKET_SECONDS: u64 = 300;

        // Task badges and inbox ownership share discovery; neither needs a scan
        // when both experiments are off.
        if !self.state.github.task_discovery_enabled() {
            return;
        }
        if self.sidebar_pull_request_scan_in_flight.get() {
            return;
        }

        let mut fingerprint = 0xf1f9_9d5e_c7a3_b21d;
        // Managed membership rides the boss document, not any session field
        // mixed below — a revision bump folds a late-loading roster (or an
        // experiment flip) into the scan.
        fingerprint = mix(fingerprint, self.boss_ui.revision);
        // (session, checkout, worktree branch) grouped by owning daemon — gh
        // runs on whichever host holds the checkout.
        let mut targets: HashMap<waku_client::DaemonKey, Vec<(Uuid, PathBuf, Option<String>)>> =
            HashMap::new();
        for session in &self.state.sessions {
            if !session.has_started() || session.archived_at.is_some() {
                continue;
            }
            // Managed sessions never render pull-request affordances, so
            // their checkouts are not worth a scan.
            if self.session_is_boss_managed(session) {
                continue;
            }
            let (cwd, branch) = match &session.workspace {
                SessionWorkspace::Worktree { path, branch, .. } => (path.clone(), branch.clone()),
                SessionWorkspace::Local => match self
                    .state
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id)
                {
                    Some(project) if !project.is_projectless() => (project.path.clone(), None),
                    _ => continue,
                },
                SessionWorkspace::NewWorktree { .. } => continue,
            };
            let owner = self.session_host(session.id);
            fingerprint = mix_uuid(fingerprint, session.id);
            if let waku_client::DaemonKey::Remote(host) = owner {
                fingerprint = mix_uuid(fingerprint, host);
            }
            fingerprint = mix(fingerprint, sidebar_status_rank(session.status));
            match &branch {
                Some(branch) => fingerprint = mix_str(fingerprint, branch),
                None => fingerprint = mix(fingerprint, u64::MAX),
            }
            targets
                .entry(owner)
                .or_default()
                .push((session.id, cwd, branch));
        }
        fingerprint = mix(fingerprint, unix_time() / RESCAN_BUCKET_SECONDS);
        if self.sidebar_pull_request_scan_fingerprint.get() == Some(fingerprint) {
            return;
        }
        if targets.is_empty() {
            self.sidebar_pull_request_scan_fingerprint
                .set(Some(fingerprint));
            self.sidebar_pull_requests.borrow_mut().clear();
            return;
        }
        self.sidebar_pull_request_scan_fingerprint
            .set(Some(fingerprint));
        let generation = self
            .sidebar_pull_request_scan_generation
            .get()
            .wrapping_add(1);
        self.sidebar_pull_request_scan_generation.set(generation);

        let mut scans = Vec::new();
        let mut offline = HashSet::new();
        for (owner, sessions) in targets {
            match self.daemons.supervisor(owner) {
                Some(supervisor) => scans.push((supervisor, sessions)),
                None => offline.extend(sessions.iter().map(|(session_id, _, _)| *session_id)),
            }
        }
        self.sidebar_pull_request_scan_in_flight.set(true);
        cx.spawn(async move |waku, cx| {
            let resolved =
                cx.background_executor()
                    .spawn(async move {
                        let mut resolved = HashMap::new();
                        for (supervisor, targets) in scans {
                            let workspace = waku_client::WorkspaceClient::new(supervisor.client());
                            // Sessions on a shared checkout resolve their branch
                            // once per directory rather than once per session.
                            let mut branches: HashMap<PathBuf, Option<String>> = HashMap::new();
                            for (_, cwd, branch) in &targets {
                                if branch.is_none() && !branches.contains_key(cwd) {
                                    let resolved_branch = match workspace.request(
                                        waku_client::WorkspaceOperation::InspectBranchMetadata {
                                            cwd: cwd.clone(),
                                            identity_only: true,
                                        },
                                    ) {
                                        Ok(waku_client::WorkspaceResult::BranchMetadata {
                                            snapshot: Some(snapshot),
                                        }) => snapshot.current,
                                        _ => None,
                                    };
                                    branches.insert(cwd.clone(), resolved_branch);
                                }
                            }
                            // And each (directory, branch) pair asks the host once.
                            let mut queries: HashMap<
                                (PathBuf, String),
                                Option<Vec<waku_client::PullRequestSummary>>,
                            > = HashMap::new();
                            for (session_id, cwd, branch) in targets {
                                let branch = branch
                                    .or_else(|| branches.get(&cwd).cloned().flatten())
                                    .filter(|branch| !branch.is_empty());
                                let Some(branch) = branch else {
                                    continue;
                                };
                                let entries =
                                    queries.entry((cwd.clone(), branch.clone())).or_insert_with(
                                        || match workspace.request(
                                            waku_client::WorkspaceOperation::ListPullRequests {
                                                cwd,
                                                head_branch: branch,
                                            },
                                        ) {
                                            Ok(waku_client::WorkspaceResult::PullRequests {
                                                entries: Some(entries),
                                            }) => Some(entries),
                                            _ => None,
                                        },
                                    );
                                if let Some(entries) = entries {
                                    resolved.insert(session_id, entries.clone());
                                }
                            }
                        }
                        resolved
                    })
                    .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.sidebar_pull_request_scan_in_flight.set(false);
                cx.notify();
                if waku.sidebar_pull_request_scan_generation.get() != generation
                    || !waku.state.github.task_discovery_enabled()
                {
                    return;
                }
                // Sessions whose host is offline keep their last-known rows.
                let mut merged = waku.sidebar_pull_requests.borrow().clone();
                merged.retain(|session_id, _| offline.contains(session_id));
                merged.extend(
                    resolved
                        .into_iter()
                        .map(|(session_id, entries)| (session_id, Rc::new(entries))),
                );
                *waku.sidebar_pull_requests.borrow_mut() = merged;
                waku.resolve_open_pr_predictions();
            });
        })
        .detach();
    }

    pub(super) fn render_sidebar(
        &self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        self.ensure_sidebar_branch_labels(cx);
        // Give the selected task first claim on capacity, even when its row
        // is outside the virtual list's viewport.
        if let Some(session) = self.selected_session() {
            self.sidebar_checkout_status_for(session, cx);
        }
        self.ensure_sidebar_pull_requests(cx);
        self.ensure_dormant_worktree_sweeps(cx);
        self.ensure_sidebar_terminal_repo_roots(cx);
        let is_resizing = self
            .panel_resize_drag
            .is_some_and(|drag| drag.target == PanelResizeTarget::Sidebar);

        let rows = self.sidebar_rows_cached();
        self.sync_sidebar_rows(&rows);
        let history_scrolled =
            self.sidebar_list_state.scroll_px_offset_for_scrollbar().y < px(-0.5);
        let history = self.render_sidebar_history(rows, cx);

        div()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .rounded_tr(px(12.))
            .rounded_br(px(12.))
            .bg(if is_resizing {
                theme.sidebar_drag_background
            } else {
                theme.sidebar
            })
            .child(self.render_sidebar_titlebar(window, cx))
            .child(
                div()
                    .flex_none()
                    .px(px(SIDEBAR_ROW_GUTTER))
                    .when_some(
                        self.focused_project_id().and_then(|project_id| {
                            self.state
                                .projects
                                .iter()
                                .find(|project| project.id == project_id)
                        }),
                        |element, project| {
                            element.child(self.render_sidebar_focused_project(project, cx))
                        },
                    )
                    .child(self.render_sidebar_new_session(window, cx)),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .on_scroll(cx.listener(|this, _, _, _| {
                        this.transcript_preloads.cancel_hover();
                    }))
                    // Leaving the history region ends a mouse-activated
                    // group-local Option the same way entering a foreign row
                    // does; keyboard engagement is untouched.
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.sidebar_group_alt_pointer_enter(!*hovered, cx);
                    }))
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(history)
                    .when(history_scrolled, |scroll| {
                        scroll.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w_full()
                                .h(hairline())
                                .bg(theme.separator),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .relative()
                    .flex()
                    .flex_col()
                    .children(self.render_sidebar_intent_status(cx))
                    .child(self.render_sidebar_footer(cx))
                    // Hovering anywhere across the bottom strip — not just
                    // the settings cog — raises the quick-action dock. The
                    // zone runs a quarter taller than the bar and reaches
                    // into the list above it; a Normal hitbox, so the rows
                    // and footer buttons beneath stay hovered and clickable.
                    .child(
                        div()
                            .id("sidebar-dock-zone")
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(DOCK_TRIGGER_HEIGHT))
                            .cursor_default()
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.sidebar_dock_zone_hovered = *hovered;
                                cx.notify();
                            }))
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                let mouse_x = f32::from(event.position.x);
                                if this.sidebar_dock_mouse_x != Some(mouse_x) {
                                    this.sidebar_dock_mouse_x = Some(mouse_x);
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }

    fn sidebar_can_preview_draft(&self, id: Uuid) -> bool {
        self.state.sidebar_composer_drafts && self.sidebar_preview_selection() != Some(id)
    }

    fn sidebar_session_height(&self, id: Uuid) -> Pixels {
        let font_size = self.state.ui_font_size;
        let height = px(NavigationRow::STANDARD.height(font_size));
        // Only started tasks appear as session rows, so their drafts are keyed by task ID.
        if self.sidebar_can_preview_draft(id)
            && self
                .composer_drafts
                .sessions
                .get(&id)
                .is_some_and(|draft| !draft.text.trim().is_empty())
        {
            height
                + px(NavigationRow::STANDARD.line_gap)
                + sp(TextRole::Detail.metrics().1).to_pixels(px(font_size))
        } else {
            height
        }
    }

    fn sidebar_item_height(&self, row: SidebarRow) -> Pixels {
        match row {
            SidebarRow::Session(id) => {
                self.sidebar_session_height(id) + px(SIDEBAR_SESSION_ROW_GAP)
            }
            _ => sidebar_row_height(row, self.state.ui_font_size),
        }
    }

    fn render_sidebar_history(
        &self,
        rows: Rc<Vec<SidebarRow>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let waku = cx.entity().downgrade();
        let list_state = self.sidebar_list_state.clone();
        let scrollbar_state = self.sidebar_scrollbar.clone();
        let fallback = self.sidebar_sticky_task.get();
        canvas(
            move |bounds, window, cx| {
                let viewport = Bounds::from_corners(
                    bounds.origin + point(px(SIDEBAR_ROW_GUTTER), Pixels::ZERO),
                    bounds.bottom_right() - point(px(SIDEBAR_ROW_GUTTER), Pixels::ZERO),
                );
                let mut list = list(list_state.clone(), {
                    let rows = rows.clone();
                    let waku = waku.clone();
                    move |index, window, cx| {
                        waku.upgrade()
                            .map(|entity| {
                                entity.update(cx, |this, cx| {
                                    this.sidebar_row(index, &rows, false, window, cx)
                                })
                            })
                            .unwrap_or_else(|| div().into_any_element())
                    }
                })
                .size_full()
                .into_any_element();
                list.prepaint_as_root(
                    viewport.origin,
                    viewport.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );

                let (active, sticky) = waku
                    .upgrade()
                    .map(|entity| {
                        entity.update(cx, |this, _| {
                            this.sidebar_history_height.set(viewport.size.height);
                            let sticky = fallback.filter(|task| {
                                task.needs_sticky(
                                    |row| this.sidebar_item_height(row),
                                    &rows,
                                    list_state.logical_scroll_top(),
                                    viewport.size.height,
                                )
                            });
                            (this.sidebar_active_row_index(&rows), sticky)
                        })
                    })
                    .unwrap_or_default();
                let active_bounds = active.and_then(|index| list_state.bounds_for_item(index));
                let mut visible = viewport;
                let mut place_edge = |edge,
                                      id: &'static str,
                                      content: &[usize],
                                      reveal,
                                      window: &mut Window,
                                      cx: &mut App| {
                    let entity = waku.upgrade()?;
                    let mut overlay =
                        entity.update(cx, |this, cx| {
                            div()
                                .id(id)
                                .debug_selector(move || id.into())
                                .block_mouse_except_scroll()
                                .w_full()
                                .children(content.iter().map(|&index| {
                                    this.sidebar_row(index, &rows, reveal, window, cx)
                                }))
                                .into_any_element()
                        });
                    let height = overlay
                        .layout_as_root(
                            size(
                                AvailableSpace::Definite(viewport.size.width),
                                AvailableSpace::MinContent,
                            ),
                            window,
                            cx,
                        )
                        .height;
                    if height >= visible.size.height {
                        return None;
                    }
                    // The fallback also yields to an active row already in the list.
                    if !reveal
                        && active_bounds.is_some_and(|row| row.bottom() > visible.bottom() - height)
                    {
                        return None;
                    }

                    // Mask the list's paint without resizing its scroll viewport.
                    // The edge row draws against the same sidebar backdrop.
                    let y = match edge {
                        SidebarEdge::Above => {
                            let y = visible.top();
                            visible.origin.y += height;
                            y
                        }
                        SidebarEdge::Below => visible.bottom() - height,
                    };
                    visible.size.height -= height;
                    overlay.prepaint_at(point(viewport.left(), y), window, cx);
                    Some(overlay)
                };

                let (above, mut below) = match active.and_then(|index| {
                    sidebar_offscreen_edge(&list_state, index).map(|edge| (index, edge))
                }) {
                    Some((index, SidebarEdge::Above)) => (
                        place_edge(
                            SidebarEdge::Above,
                            "sidebar-active-above",
                            &[index],
                            true,
                            window,
                            cx,
                        ),
                        None,
                    ),
                    Some((index, SidebarEdge::Below)) => (
                        None,
                        place_edge(
                            SidebarEdge::Below,
                            "sidebar-active-below",
                            &[index],
                            true,
                            window,
                            cx,
                        ),
                    ),
                    None => (None, None),
                };
                if below.is_none()
                    && let Some(task) = sticky
                {
                    below = place_edge(
                        SidebarEdge::Below,
                        "sidebar-sticky-task",
                        &[task.header, task.task],
                        false,
                        window,
                        cx,
                    );
                }

                let mut scrollbar = div()
                    .relative()
                    .size_full()
                    .child(scrollbar::vertical(&list_state, &scrollbar_state))
                    .into_any_element();
                scrollbar.prepaint_as_root(
                    bounds.origin,
                    size(bounds.size.width, visible.bottom() - bounds.top())
                        .map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                (list, above, below, scrollbar, visible)
            },
            |_, (mut list, above, below, mut scrollbar, visible), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds: visible }), |window| {
                    list.paint(window, cx);
                });
                for mut overlay in [above, below].into_iter().flatten() {
                    overlay.paint(window, cx);
                }
                scrollbar.paint(window, cx);
            },
        )
        .size_full()
    }

    fn sidebar_active_row_index(&self, rows: &[SidebarRow]) -> Option<usize> {
        if !self.session_surface_active() || self.live_deliverable_page().is_some() {
            return None;
        }
        let id = self
            .pending_session_activation
            .map(|pending| pending.session_id)
            .or(self.state.selected_session)?;
        if let Some((cached_id, index)) = self.sidebar_active_row.get()
            && cached_id == id
        {
            return index;
        }
        let index = sidebar_session_row_index(rows, id);
        self.sidebar_active_row.set(Some((id, index)));
        index
    }

    pub(super) fn reveal_sticky_sidebar_task(
        &self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.sidebar_rows_cached();
        self.sync_sidebar_rows(&rows);
        let Some(index) = sidebar_session_row_index(&rows, id) else {
            return;
        };
        if let Some(offset) = sidebar_reveal_offset(
            |row| self.sidebar_item_height(row),
            &rows,
            index,
            self.sidebar_list_state.logical_scroll_top(),
            self.sidebar_history_height.get(),
        ) {
            self.sidebar_list_state.scroll_to(offset);
        }
        let menu = if matches!(rows[index], SidebarRow::Planning(_)) {
            self.menu_handle(format!("boss-planning-{id}"), cx)
        } else {
            self.menu_handle(format!("session-{id}"), cx)
        };
        window.focus(menu.trigger_focus_handle(), cx);
        cx.notify();
    }

    /// Keep a terminal row visible without disturbing the sidebar when it
    /// is already fully inside the viewport.
    pub(super) fn reveal_sidebar_terminal(&self, terminal_id: Uuid) {
        let rows = self.sidebar_rows_cached();
        self.sync_sidebar_rows(&rows);
        if let Some(index) = rows
            .iter()
            .position(|row| *row == SidebarRow::Terminal(terminal_id))
        {
            reveal_sidebar_list_row(
                |row| self.sidebar_item_height(row),
                &self.sidebar_list_state,
                &rows,
                index,
                self.sidebar_sticky_task.get(),
                self.sidebar_history_height.get(),
            );
        }
    }

    /// A landed task opens its group unless it belongs to an employee.
    /// A dormant task stays dormant but needs a visible row to highlight.
    /// Under Date grouping dormant sessions sit
    /// in the Dormant section, so it opens and reveals older tasks if needed.
    /// Under Project grouping the session's dormant tail raises its reveal count
    /// far enough to include the row. Neither wakes the task.
    pub(super) fn reveal_landed_or_dormant_sidebar_session(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if self.state.sidebar_show_landed
            && session.pinned_at.is_none()
            && !self.session_is_rushed(session_id)
            && sidebar_landed_recency(session).is_some()
        {
            if self.session_is_employee(session) {
                return;
            }
            self.set_sidebar_group_collapsed(SidebarGroup::Landed, false, cx);
            let rows = self.sidebar_rows_cached();
            if !rows.contains(&SidebarRow::Session(session_id))
                && rows.iter().any(|row| {
                    matches!(row, SidebarRow::ShowOlderTasks(SidebarGroup::Landed, _))
                })
            {
                self.expand_sidebar_older_tasks(SidebarGroup::Landed, cx);
            }
            return;
        }
        if !self.session_dormant_now(session) {
            return;
        }
        match self.state.sidebar_grouping {
            SidebarGrouping::Date => {
                let older = sidebar_older_task_boundary(session, self.state.sidebar_ordering)
                    <= unix_time();
                self.set_sidebar_group_collapsed(SidebarGroup::Dormant, false, cx);
                if older
                    && !self
                        .sidebar_rows_cached()
                        .contains(&SidebarRow::Session(session_id))
                {
                    self.expand_sidebar_older_tasks(SidebarGroup::Dormant, cx);
                }
            }
            SidebarGrouping::Project => {
                // Rebuild the session ordering so the dormant-tail position
                // — and therefore the reveal count the row needs — matches
                // what `sidebar_rows` will render.
                let mut sorted_sessions = self
                    .state
                    .sessions
                    .iter()
                    .filter(|session| {
                        session.has_started()
                            && session.archived_at.is_none()
                            && !session.is_side_chat()
                            && !self.state.qa_session_ids.contains(&session.id)
                            && !self.friend_sessions.contains_key(&session.id)
                            && !self.session_is_boss_managed(session)
                            && (!self.state.sidebar_show_landed
                                || sidebar_landed_recency(session).is_none())
                    })
                    .collect::<Vec<_>>();
                sort_sidebar_sessions(&mut sorted_sessions, self.state.sidebar_ordering);
                let now = unix_time();
                let threshold = dormant_threshold_secs(self.state.dormant_after_days);
                let dormant_set = sorted_sessions
                    .iter()
                    .filter(|session| session_dormant(session, now, threshold))
                    .map(|session| session.id)
                    .collect::<HashSet<_>>();
                let projectless_root = crate::projectless::workspace_root();
                let projectless_project_ids = self
                    .state
                    .projects
                    .iter()
                    .filter(|project| {
                        sidebar_project_is_projectless(project, projectless_root.as_deref())
                    })
                    .map(|project| project.id)
                    .collect::<HashSet<_>>();
                let starred = sessions::starred_project_ids(&self.state.projects);
                let mut project_groups =
                    project_sidebar_groups(&sorted_sessions, &projectless_project_ids, &starred);
                if self.state.sidebar_project_ordering == SidebarProjectOrdering::Manual {
                    order_project_sidebar_groups_manually(
                        &mut project_groups,
                        &starred,
                        &self.state.sidebar_project_order,
                    );
                }
                for (group, sessions) in project_groups {
                    let Some(position) = sessions
                        .iter()
                        .filter(|id| dormant_set.contains(id))
                        .position(|id| *id == session_id)
                    else {
                        continue;
                    };
                    let reveals = self
                        .sidebar_project_dormant_reveals
                        .entry(group)
                        .or_default();
                    if *reveals <= position {
                        *reveals = position + 1;
                        self.sidebar_rows_fingerprint.set(None);
                    }
                    break;
                }
            }
        }
    }

    /// ⌘n — activate the nth task currently listed in the sidebar.
    pub(super) fn select_sidebar_session_action(
        &mut self,
        action: &SelectSidebarSession,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.sidebar_rows_cached();
        let Some(session_id) = sidebar_shortcut_target_ids(&rows).nth(action.index) else {
            return;
        };
        // Mirror the click path: a pending inline rename commits before the
        // selection moves.
        if self.session_rename.is_some() {
            self.commit_session_rename(cx);
        }
        if self.terminal_rename.is_some() {
            self.commit_terminal_rename(cx);
        }
        self.settings_page = None;
        self.select_session(session_id, cx);
    }

    /// Arm or clear the ⌘-hold row chips as the primary modifier changes.
    /// The chips advertise a bare ⌘1–⌘9 chord, so any second modifier —
    /// held first or added mid-hold — keeps them hidden; releasing back to
    /// the bare modifier re-arms the delay. A hold that already spent ⌘ on
    /// a chord stays quiet until ⌘ comes all the way back up.
    pub(super) fn sidebar_shortcuts_modifiers_changed(
        &mut self,
        event: &gpui::ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Delay the visual Option state so quick uses of the modifier for
        // ordinary shortcuts do not flash model details or sweep controls.
        if event.modifiers.alt != self.sidebar_alt_modifier_down {
            self.sidebar_alt_modifier_down = event.modifiers.alt;
            // Terminal split controls switch direction immediately on Option/Alt.
            cx.notify();
            self.sidebar_alt_generation = self.sidebar_alt_generation.wrapping_add(1);
            let generation = self.sidebar_alt_generation;
            if !event.modifiers.alt {
                if self.sidebar_alt_held {
                    self.sidebar_alt_held = false;
                    cx.notify();
                }
            } else {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SIDEBAR_ALT_PEEK_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.sidebar_alt_generation != generation
                            || !this.sidebar_alt_modifier_down
                        {
                            return;
                        }
                        this.sidebar_alt_held = true;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        self.sidebar_shortcut_hint_generation =
            self.sidebar_shortcut_hint_generation.wrapping_add(1);
        if !event.modifiers.secondary(cx) {
            self.sidebar_shortcut_hint_chord_used = false;
        }
        if event.modifiers != gpui::Modifiers::secondary_key(cx)
            || !self.state.sidebar_shortcut_tags
            || !self.sidebar_multi_selection.is_empty()
        {
            if self.sidebar_shortcut_hints {
                self.sidebar_shortcut_hints = false;
                cx.notify();
            }
            return;
        }
        if self.sidebar_shortcut_hints || self.sidebar_shortcut_hint_chord_used {
            return;
        }
        let generation = self.sidebar_shortcut_hint_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(SIDEBAR_SHORTCUT_HOLD_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar_shortcut_hint_generation != generation {
                    return;
                }
                this.sidebar_shortcut_hints = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// A ⌘-modified keystroke spends the current hold: the user already put
    /// the modifier to work, so the chips stay down until ⌘ comes back up.
    /// Registered on the capture phase so chords a binding claims count the
    /// same as unclaimed ones; a pending reveal timer is cancelled by the
    /// generation bump.
    pub(super) fn sidebar_shortcuts_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.keystroke.modifiers.secondary(cx) {
            return;
        }
        self.sidebar_shortcut_hint_chord_used = true;
        self.sidebar_shortcut_hint_generation =
            self.sidebar_shortcut_hint_generation.wrapping_add(1);
        if self.sidebar_shortcut_hints {
            self.sidebar_shortcut_hints = false;
            cx.notify();
        }
    }

    /// Window deactivation delivers no modifiers-changed event, so ⌘-hold
    /// chips would stay painted while the app sits in the background.
    pub(super) fn sidebar_shortcuts_window_deactivated(&mut self, cx: &mut Context<Self>) {
        self.sidebar_shortcut_hint_generation =
            self.sidebar_shortcut_hint_generation.wrapping_add(1);
        self.sidebar_shortcut_hint_chord_used = false;
        if std::mem::take(&mut self.sidebar_alt_modifier_down) {
            cx.notify();
        }
        self.sidebar_alt_generation = self.sidebar_alt_generation.wrapping_add(1);
        if self.sidebar_alt_held {
            self.sidebar_alt_held = false;
            cx.notify();
        }
        if self.sidebar_shortcut_hints {
            self.sidebar_shortcut_hints = false;
            cx.notify();
        }
        if self.sidebar_group_alt.take().is_some() {
            cx.notify();
        }
    }

    /// The engaged group-local Option header, validated against the rows
    /// snapshot: the stored position must still head the group it armed on.
    /// A rebuilt, regrouped, or shifted list drops the engagement rather
    /// than letting it drift onto whatever row inherited the index.
    fn sidebar_group_alt_engagement(&self, rows: &[SidebarRow]) -> Option<SidebarGroupAlt> {
        let engaged = self.sidebar_group_alt.get()?;
        if !sidebar_group_alt_active(rows, engaged) {
            self.sidebar_group_alt.set(None);
            return None;
        }
        Some(engaged)
    }

    /// Toggle the group-local modifier. Mouse activation lasts until the
    /// pointer leaves the group; keyboard activation stays engaged until
    /// explicitly released so its controls remain reachable without a mouse.
    fn toggle_sidebar_group_alt(
        &mut self,
        row: usize,
        group: SidebarGroup,
        sticky: bool,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .sidebar_group_alt
            .get()
            .is_some_and(|alt| alt.row == row && alt.group == group);
        let rows = self.sidebar_rows_snapshot.borrow().clone();
        let boss = sidebar_group_alt_boss(&rows, row, group);
        self.sidebar_group_alt
            .set((!active).then_some(SidebarGroupAlt {
                row,
                group,
                boss,
                sticky,
            }));
        cx.notify();
    }

    /// Release the engagement — sticky or not — repainting only when one
    /// was armed.
    fn clear_sidebar_group_alt(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_group_alt.take().is_some() {
            cx.notify();
        }
    }

    /// A pointer entering a row outside a mouse-activated group ends the arm:
    /// the arm lives while the pointer stays inside the engaged header and
    /// its member rows, so the controls the modifier reveals stay reachable
    /// after the pointer leaves the small header control itself.
    fn sidebar_group_alt_pointer_enter(&mut self, foreign: bool, cx: &mut Context<Self>) {
        if foreign
            && self
                .sidebar_group_alt
                .get()
                .is_some_and(|alt| !alt.sticky)
        {
            self.sidebar_group_alt.set(None);
            cx.notify();
        }
    }

    /// The dormancy rule evaluated at the current time under the configured
    /// threshold — the one predicate rows, menus, and the worktree sweep all
    /// agree on.
    pub(super) fn session_dormant_now(&self, session: &AgentSession) -> bool {
        session_dormant(
            session,
            unix_time(),
            dormant_threshold_secs(self.state.dormant_after_days),
        )
    }

    /// One daemon's draft planning sessions, ordered the way its
    /// `BossState.planning` records them — creation order. A session whose
    /// planning marker reached the catalog ahead of the boss document
    /// (the two arrive on different sync channels) still rows under its
    /// boss, appended after the recorded order.
    fn sidebar_planning_session_ids(&self, key: waku_client::DaemonKey) -> Vec<Uuid> {
        let state = self.boss_ui.states.get(&key);
        let live = |session_id: Uuid| {
            self.state.sessions.iter().any(|session| {
                session.id == session_id && sidebar_planning_session_visible(session, state)
            })
        };
        let mut ids: Vec<Uuid> = self
            .boss_ui
            .states
            .get(&key)
            .into_iter()
            .flat_map(|state| state.planning.iter().map(|plan| plan.session_id))
            .filter(|session_id| live(*session_id))
            .collect();
        let mut unrecorded: Vec<&AgentSession> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                sidebar_planning_session_visible(session, state)
                    && !ids.contains(&session.id)
                    && self.daemons.session_owner(session.id) == key
            })
            .collect();
        unrecorded.sort_by_key(|session| session.created_at);
        ids.extend(unrecorded.iter().map(|session| session.id));
        ids
    }

    /// The sidebar row snapshot, rebuilt only when its inputs move.
    ///
    /// The sidebar re-renders at pulse cadence whenever one of its session
    /// rows shows a working spinner, and rebuilding the snapshot sorts every
    /// started session and runs calendar math per session — far too much per
    /// tick for values that move at most once per stream commit. The
    /// fingerprint is an allocation-free scan of exactly what
    /// [`Self::sidebar_rows`] reads: started sessions with their project and
    /// recency, the presentation preferences, the collapsed-group set,
    /// the local grouping day, elapsed days for Date grouping, busy state for
    /// Date grouping and older-task folding, and derived dormancy.
    pub(super) fn sidebar_rows_cached(&self) -> Rc<Vec<SidebarRow>> {
        let dates = SidebarDateContext::new(Local::now(), self.state.sidebar_day_start_hour);
        let now = dates.now;
        let mut fingerprint = mix(0x51de_ba5e_5eed_c0de, dates.today.num_days_from_ce() as u64);
        fingerprint = mix(fingerprint, u64::from(dates.day_start_hour));
        fingerprint = mix(fingerprint, dates.calendar_year as u64);
        fingerprint = mix(fingerprint, self.boss_ui.revision);
        let active_request = self
            .active_boss_request_session()
            .map(|id| (self.daemons.session_owner(id), id));
        if let Some((owner, id)) = active_request {
            fingerprint = mix_uuid(fingerprint, id);
            if let waku_client::DaemonKey::Remote(host) = owner {
                fingerprint = mix_uuid(fingerprint, host);
            }
        }
        fingerprint = mix(fingerprint, self.sidebar_intents.revision);
        // Pending archives stay hidden even if another update still carries
        // an unarchived session. HashMap iteration must not affect the cache.
        let pending_archives = self
            .pending_task_metadata
            .archiving_ids()
            .fold(0u64, |combined, id| combined.wrapping_add(mix_uuid(0, id)));
        fingerprint = mix(fingerprint, pending_archives);
        fingerprint = mix(fingerprint, u64::from(self.state.sidebar_employee_groups));
        fingerprint = mix(fingerprint, u64::from(self.state.sidebar_show_landed));
        let group_related_tasks = self.state.sidebar_group_related_tasks;
        fingerprint = mix(fingerprint, u64::from(group_related_tasks));
        fingerprint = mix(
            fingerprint,
            match self.state.sidebar_grouping {
                SidebarGrouping::Project => 1,
                SidebarGrouping::Date => 2,
            },
        );
        fingerprint = mix(
            fingerprint,
            match self.state.sidebar_ordering {
                SidebarOrdering::LastUpdated => 1,
                SidebarOrdering::LastCreated => 2,
            },
        );
        fingerprint = mix(
            fingerprint,
            match self.state.sidebar_project_ordering {
                SidebarProjectOrdering::Recent => 1,
                SidebarProjectOrdering::Manual => 2,
            },
        );
        fingerprint = mix(fingerprint, u64::from(self.state.projects_page_enabled));
        fingerprint = mix(fingerprint, u64::from(self.state.github.inbox_enabled));
        fingerprint = mix(fingerprint, u64::from(self.state.phase_routing_enabled));
        // The Boss gate decides whether boss rows, managed-session
        // filtering, and deliverables join the list at all — with an empty
        // roster the session loop alone cannot see the flip.
        fingerprint = mix(fingerprint, u64::from(self.state.boss_experiment_enabled));
        // Counsel's row hides on its own flag per host — remote hosts hold
        // their own settings mirror, so mix every host's effective gate.
        for key in &self.boss_ui.hosts {
            fingerprint = mix(fingerprint, u64::from(self.counsel_enabled_on(*key)));
        }
        fingerprint = mix_uuid(
            fingerprint,
            self.focused_project_id().unwrap_or(Uuid::nil()),
        );
        // Dormancy is part of every row's placement: mix the derived flag,
        // not the clock it is measured against, so the snapshot only rebuilds
        // on real transitions.
        let dormant_threshold = dormant_threshold_secs(self.state.dormant_after_days);
        let landed_folded = self.state.sidebar_show_landed
            && self.sidebar_older_tasks_folded(SidebarGroup::Landed);
        let pinned_folded = self.sidebar_older_tasks_folded(SidebarGroup::Pinned);
        let dormant_folded = self.state.sidebar_grouping == SidebarGrouping::Date
            && self.sidebar_older_tasks_folded(SidebarGroup::Dormant);
        fingerprint = mix(
            fingerprint,
            self.state.dormant_after_days.unwrap_or(0) as u64,
        );
        let selected = self.sidebar_preview_selection();
        for session in &self.state.sessions {
            if !session.has_started()
                || session.archived_at.is_some()
                || session.is_side_chat()
                || self.state.qa_session_ids.contains(&session.id)
                || self.friend_sessions.contains_key(&session.id)
                || self.session_is_boss_managed(session)
            {
                continue;
            }
            fingerprint = mix_uuid(fingerprint, session.id);
            if group_related_tasks && let Some(root) = session.spawn_group_root {
                fingerprint = mix_uuid(fingerprint, root);
            }
            fingerprint = mix_uuid(fingerprint, session.project_id);
            fingerprint = mix(fingerprint, sidebar_session_timestamp(session));
            if self.state.sidebar_ordering == SidebarOrdering::LastCreated {
                fingerprint = mix(fingerprint, session.created_at);
            }
            let landed_recency = if self.state.sidebar_show_landed {
                sidebar_landed_recency(session)
            } else {
                None
            };
            if self.state.sidebar_show_landed {
                fingerprint = mix(fingerprint, landed_recency.unwrap_or(0));
                if landed_folded && let Some(recency) = landed_recency {
                    fingerprint = mix(
                        fingerprint,
                        u64::from(sidebar_landed_older_task_boundary(recency) > now),
                    );
                }
            }
            let pinned = session.pinned_at.is_some();
            let busy = session.is_busy();
            let dormant = session_dormant(session, now, dormant_threshold);
            let older_tasks_folded = if pinned {
                pinned_folded
            } else if landed_recency.is_some() {
                landed_folded
            } else {
                dormant && dormant_folded
            };
            if older_tasks_folded {
                fingerprint = mix(
                    fingerprint,
                    u64::from(self.keep_sidebar_preview_task(session.id, selected)),
                );
            }
            if self.state.sidebar_grouping == SidebarGrouping::Date || older_tasks_folded {
                fingerprint = mix(fingerprint, u64::from(busy));
            }
            if self.state.sidebar_grouping == SidebarGrouping::Date {
                // Crossing an elapsed-day boundary must invalidate the rows
                // even when neither the session nor the local date changes.
                fingerprint = mix(
                    fingerprint,
                    (now.saturating_sub(sidebar_session_timestamp(session)) / 86_400).min(30),
                );
            }
            fingerprint = mix(fingerprint, u64::from(pinned));
            if !busy && ((pinned && pinned_folded) || (!pinned && dormant && dormant_folded)) {
                fingerprint = mix(
                    fingerprint,
                    u64::from(
                        sidebar_older_task_boundary(session, self.state.sidebar_ordering) > now,
                    ),
                );
            }
            fingerprint = mix(fingerprint, u64::from(session.incognito));
            fingerprint = mix(fingerprint, u64::from(dormant));
        }
        // A remote host's tasks hide until its first connect this session —
        // the rows a connect reveals move no session field, so each host's
        // visibility predicate is part of the input.
        for host in &self.state.remote_hosts {
            fingerprint = mix_uuid(fingerprint, host.id);
            fingerprint = mix(
                fingerprint,
                u64::from(self.remote_host_tasks_visible(host.id)),
            );
        }
        // Planning sessions skip the loop above as boss-managed, but they
        // carry rows of their own — their lifecycle lands on a different
        // sync channel than the boss document's revision, so identity,
        // archive state, and the freeze flag all need mixing here.
        for session in &self.state.sessions {
            if session.planning.is_none() {
                continue;
            }
            fingerprint = mix_uuid(fingerprint, session.id);
            fingerprint = mix(fingerprint, u64::from(session.archived_at.is_some()));
            fingerprint = mix(fingerprint, sidebar_session_timestamp(session));
            fingerprint = mix(
                fingerprint,
                u64::from(
                    session
                        .planning
                        .as_ref()
                        .is_some_and(|planning| planning.finalized_at.is_some()),
                ),
            );
        }
        if self.state.sidebar_grouping == SidebarGrouping::Project {
            for project in &self.state.projects {
                fingerprint = mix_uuid(fingerprint, project.id);
                fingerprint = mix(fingerprint, u64::from(project.starred));
            }
            for entry in &self.state.sidebar_project_order {
                fingerprint = match entry {
                    SidebarProjectOrderEntry::Project(project_id) => {
                        mix_uuid(mix(fingerprint, 1), *project_id)
                    }
                    SidebarProjectOrderEntry::Chats => mix(fingerprint, 2),
                };
            }
            // A map has no stable iteration order; combine order-independently.
            let revealed =
                self.sidebar_project_reveal_counts
                    .iter()
                    .fold(0u64, |combined, (group, count)| {
                        combined.wrapping_add(group.mix_fingerprint(*count as u64))
                    });
            let dormant_revealed = self.sidebar_project_dormant_reveals.iter().fold(
                0u64,
                |combined, (group, count)| {
                    combined.wrapping_add(group.mix_fingerprint(*count as u64))
                },
            );
            fingerprint = mix(
                mix(
                    fingerprint,
                    (self.sidebar_project_reveal_counts.len() as u64)
                        .wrapping_add(self.sidebar_project_dormant_reveals.len() as u64),
                ),
                revealed.wrapping_add(dormant_revealed),
            );
        }
        // Deliverable content rides the boss-state revision mixed above; the one
        // transition it cannot see is a deliverable aging out of the recency
        // window, so the recent count joins the fingerprint. Pinned,
        // dormant, and archived rows cannot age out — only an untouched
        // live deliverable counts.
        let recent_deliverables = self
            .boss_ui
            .states
            .values()
            .flat_map(|state| &state.deliverables)
            .filter(|deliverable| {
                deliverable.archived_at.is_none()
                    && deliverable.dormant_at.is_none()
                    && deliverable.pinned_at.is_none()
                    && deliverable.plan_id.is_none()
                    && now.saturating_sub(deliverable.updated_at) < SIDEBAR_DELIVERABLE_RECENT_SECS
            })
            .count() as u64;
        fingerprint = mix(fingerprint, recent_deliverables);
        // Both folds' reveal counts drive row membership too — the
        // project-grouping map fold above only runs under project grouping.
        fingerprint = mix(
            fingerprint,
            self.sidebar_project_reveal_counts
                .get(&SidebarGroup::Deliverables)
                .copied()
                .unwrap_or_default() as u64,
        );
        fingerprint = mix(
            fingerprint,
            self.sidebar_project_dormant_reveals
                .get(&SidebarGroup::Deliverables)
                .copied()
                .unwrap_or_default() as u64,
        );
        // A set has no stable iteration order; combine order-independently.
        let collapsed = self
            .sidebar_collapsed_groups
            .iter()
            .fold(0u64, |combined, group| {
                combined.wrapping_add(group.mix_fingerprint(0))
            });
        fingerprint = mix(
            mix(fingerprint, self.sidebar_collapsed_groups.len() as u64),
            collapsed,
        );
        // Archived-sidebar employees leave the idle roster — the set is a
        // BTreeSet, so iteration is already order-stable.
        for id in &self.state.sidebar_archived_employees {
            fingerprint = mix_uuid(fingerprint, *id);
        }
        // An employee's session archive flag lives off the roster, so the
        // boss-state revision cannot see it flip; the session loop above
        // skips boss-managed sessions outright. Mix each rostered id's flag
        // order-independently like the collapsed-set fold.
        let archived_employees =
            self.boss_ui
                .recent
                .values()
                .flatten()
                .fold(0u64, |combined, id| {
                    let archived = self
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == *id)
                        .is_some_and(|session| session.archived_at.is_some());
                    combined.wrapping_add(mix_uuid(u64::from(archived), *id))
                });
        fingerprint = mix(fingerprint, archived_employees);
        // An employee held out for its avatar raster moves the snapshot
        // on a wake the boss revision cannot see — each shown,
        // expanded-group candidate's pending state joins the fingerprint
        // so the raster landing or the wait lapsing rebuilds the rows.
        let mut avatar_waits = std::collections::BTreeSet::new();
        for id in self.boss_ui.recent.values().flatten() {
            if !sidebar_employee_shown(
                id,
                &self.state.sessions,
                &self.state.sidebar_archived_employees,
                self.boss_ui.working.contains(id),
            ) || self
                .sidebar_collapsed_groups
                .contains(&self.sidebar_employee_group(*id))
            {
                continue;
            }
            if !self.sidebar_employee_avatar_ready(*id) {
                avatar_waits.insert(*id);
            }
        }
        fingerprint = mix(fingerprint, avatar_waits.len() as u64);
        for id in avatar_waits {
            fingerprint = mix_uuid(fingerprint, id);
        }
        // The Terminals group reads its ids in list order plus each row's
        // pin state — pinned rows survive the fold, so both feed the rows.
        // The selected standalone terminal survives the fold too, so while
        // the group is collapsed the selection joins the fingerprint.
        for terminal_id in self.sidebar_terminal_ids() {
            fingerprint = mix_uuid(fingerprint, terminal_id);
            fingerprint = mix(
                fingerprint,
                u64::from(
                    self.terminal_records
                        .get(&terminal_id)
                        .is_some_and(|record| record.pinned),
                ),
            );
        }
        if self
            .sidebar_collapsed_groups
            .contains(&SidebarGroup::Terminals)
            && let Some(terminal_id) = self.selected_terminal
        {
            fingerprint = mix_uuid(fingerprint, terminal_id);
        }
        if self.sidebar_rows_fingerprint.get() != Some(fingerprint) {
            // Resolve before avatar gating: an arriving live employee must
            // reopen its group even while its face is still being prepared.
            self.sidebar_employee_folds.borrow_mut().refresh(
                self.boss_ui
                    .active
                    .values()
                    .flatten()
                    .chain(self.boss_ui.recent.values().flatten())
                    .filter(|id| {
                        !self.sidebar_task_archiving(id)
                            && sidebar_employee_shown(
                                id,
                                &self.state.sessions,
                                &self.state.sidebar_archived_employees,
                                self.boss_ui.working.contains(id),
                            )
                    })
                    .map(|id| {
                        (
                            self.sidebar_employee_group(*id),
                            self.boss_ui.expired.contains(id),
                        )
                    }),
            );
            let roots = if group_related_tasks {
                self.state
                    .sessions
                    .iter()
                    .filter_map(|task| Some((task.id, task.spawn_group_root?)))
                    .collect()
            } else {
                HashMap::new()
            };
            let (rows, collapsed_members, deliverables_unread, sticky_task) =
                self.sidebar_rows(dates, &roots, active_request);
            // A rebuilt snapshot can move the armed group-local Option
            // header — validate it before rows re-render against the drift.
            self.sidebar_group_alt_engagement(&rows);
            *self.sidebar_rows_snapshot.borrow_mut() = Rc::new(rows);
            *self.sidebar_task_group_roots.borrow_mut() = roots;
            self.sidebar_sticky_task.set(sticky_task);
            *self.sidebar_collapsed_group_members.borrow_mut() = Rc::new(collapsed_members);
            self.sidebar_deliverables_unread.set(deliverables_unread);
            self.sidebar_rows_fingerprint.set(Some(fingerprint));
        }
        self.sidebar_rows_snapshot.borrow().clone()
    }

    /// Snapshot the session history as a flat list of lightweight rows under
    /// the current grouping and ordering preferences. Collapsed groups also
    /// report their member session ids so a folded header can aggregate the
    /// unread state of rows it hides.
    fn sidebar_rows(
        &self,
        dates: SidebarDateContext,
        roots: &HashMap<Uuid, Uuid>,
        active_request: Option<(waku_client::DaemonKey, Uuid)>,
    ) -> (
        Vec<SidebarRow>,
        HashMap<SidebarGroup, Vec<Uuid>>,
        bool,
        Option<SidebarStickyTask>,
    ) {
        let mut sorted_sessions = self
            .state
            .sessions
            .iter()
            // Side chats are panel content under their parent, never rows.
            // QA conversations belong to their dedicated review windows.
            // Watched friend sessions aren't sidebar rows either — they
            // open from the friends panel and stay out of local history.
            // Boss-managed sessions have dedicated Boss/Employee rows in
            // the boss section; repeating them as ordinary tasks is a
            // duplicate. And tasks on a remote host that has never been
            // online this session hide entirely until it first connects.
            .filter(|session| {
                session.has_started()
                    && session.archived_at.is_none()
                    && !self.sidebar_task_archiving(&session.id)
                    && !session.is_side_chat()
                    && !self.state.qa_session_ids.contains(&session.id)
                    && !self.friend_sessions.contains_key(&session.id)
                    && session
                        .planning
                        .as_ref()
                        .is_none_or(|planning| planning.finalized_at.is_none())
                    && (!self.state.boss_experiment_enabled
                        || !self.session_is_boss_managed(session))
                    && sidebar_task_visible_for_host(
                        self.session_host(session.id),
                        |host| self.remote_host_connected(host),
                        |host| self.remote_hosts_seen_online.contains(&host),
                    )
            })
            .collect::<Vec<_>>();
        // A focused project narrows the whole history to its tasks — the
        // pinned, date, and project grouping below only ever sees them.
        if let Some(focused) = self.focused_project_id() {
            sorted_sessions.retain(|session| session.project_id == focused);
        }
        sort_sidebar_sessions(&mut sorted_sessions, self.state.sidebar_ordering);

        // Swept and stale sessions are dormant; where they land depends on
        // the grouping — a trailing Dormant section under Date, a
        // below-the-fold tail inside each project under Project.
        let now = dates.now;
        let threshold = dormant_threshold_secs(self.state.dormant_after_days);
        let dormant_set = sorted_sessions
            .iter()
            .filter(|session| session_dormant(session, now, threshold))
            .map(|session| session.id)
            .collect::<HashSet<_>>();

        // The Projects row is experimental chrome — absent while its opt-in
        // is off.
        let mut rows = vec![SidebarRow::Search];
        if self.state.projects_page_enabled {
            rows.push(SidebarRow::Projects);
        }
        // The Inbox row has its own GitHub opt-in.
        if self.state.github.inbox_enabled {
            rows.push(SidebarRow::Inbox);
        }

        // The Terminals group sits between the search field and the session
        // history. Its header renders even with no terminals — expanding an
        // empty group is how a first global terminal is made — and folding
        // it keeps the pinned rows plus the selected standalone terminal,
        // which stays on screen however the user left the group.
        let terminals_collapsed = self
            .sidebar_collapsed_groups
            .contains(&SidebarGroup::Terminals);
        let mut collapsed_members: HashMap<SidebarGroup, Vec<Uuid>> = HashMap::new();
        rows.push(SidebarRow::Header(SidebarGroup::Terminals));
        let terminal_ids = self.sidebar_terminal_ids().collect::<Vec<_>>();
        if terminals_collapsed {
            collapsed_members.insert(SidebarGroup::Terminals, terminal_ids.clone());
        }
        for terminal_id in terminal_ids {
            if !terminals_collapsed
                || self
                    .terminal_records
                    .get(&terminal_id)
                    .is_some_and(|record| {
                        record.pinned
                            || (record.session.is_none()
                                && (self.selected_terminal == Some(terminal_id)
                                    || self.docked_terminal == Some(terminal_id)))
                    })
            {
                rows.push(SidebarRow::Terminal(terminal_id));
            }
        }
        // Deliverables an employee produced and the boss published stay in the
        // utility cluster beside Terminals, above the spacer before the Boss
        // block. Under project grouping they keep this dedicated group rather
        // than folding into a project — a deliverable's detail line names its
        // file, not a project.
        let (recent_deliverables, dormant_deliverables) = if self.state.boss_experiment_enabled {
            sidebar_recent_deliverables(&self.boss_ui.states, now)
        } else {
            (Vec::new(), Vec::new())
        };
        let deliverables_unread = sidebar_deliverables_have_unread(
            &self.boss_ui.states,
            &recent_deliverables,
            &dormant_deliverables,
        );
        if !recent_deliverables.is_empty() || !dormant_deliverables.is_empty() {
            let collapsed = self
                .sidebar_collapsed_groups
                .contains(&SidebarGroup::Deliverables);
            if collapsed {
                collapsed_members.insert(
                    SidebarGroup::Deliverables,
                    recent_deliverables
                        .iter()
                        .chain(&dormant_deliverables)
                        .map(|(_, id)| *id)
                        .collect(),
                );
            }
            rows.push(SidebarRow::Header(SidebarGroup::Deliverables));
            if !collapsed {
                // The group folds like a project section: live rows cap at
                // SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE behind "Show more",
                // then a swept deliverable keeps a "Show dormant" fold row
                // rather than vanishing.
                let revealed_live = self
                    .sidebar_project_reveal_counts
                    .get(&SidebarGroup::Deliverables)
                    .copied()
                    .unwrap_or_default();
                let revealed_dormant = self
                    .sidebar_project_dormant_reveals
                    .get(&SidebarGroup::Deliverables)
                    .copied()
                    .unwrap_or_default();
                let (visible, fold) = visible_deliverable_rows(
                    &recent_deliverables,
                    &dormant_deliverables,
                    &self.boss_ui.states,
                    SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE,
                    revealed_live,
                    revealed_dormant,
                );
                rows.extend(
                    visible
                        .into_iter()
                        .map(|(key, id)| SidebarRow::Deliverable(key, id)),
                );
                rows.extend(fold.map(|fold| fold.row(SidebarGroup::Deliverables)));
            }
        }
        // Separate the whole utility cluster from the Boss block below.
        rows.push(SidebarRow::GroupSpacer);

        if self.state.boss_experiment_enabled && !self.boss_ui.hosts.is_empty() {
            let boss_rows_start = rows.len();
            for key in &self.boss_ui.hosts {
                rows.push(SidebarRow::Boss(*key));
                if let Some((_, id)) = active_request.filter(|(owner, _)| owner == key) {
                    rows.push(SidebarRow::BossRequest(id));
                }
                // Planning sessions group directly under the boss and above
                // its employees — they are the boss's own work, not
                // delegated tasks. The fold flag is shared across hosts like
                // the employee groups', so the member lists merge too.
                let planning_ids = self
                    .sidebar_planning_session_ids(*key)
                    .into_iter()
                    .filter(|id| !self.sidebar_task_archiving(id))
                    .collect::<Vec<_>>();
                if !self.state.sidebar_employee_groups {
                    let employees = self
                        .boss_ui
                        .active
                        .get(key)
                        .into_iter()
                        .flatten()
                        .chain(
                            self.boss_ui
                                .recent
                                .get(key)
                                .into_iter()
                                .flatten()
                                .filter(|id| !self.boss_ui.working.contains(id)),
                        )
                        .copied()
                        .filter(|id| {
                            !self.sidebar_task_archiving(id)
                                && sidebar_employee_shown(
                                    id,
                                    &self.state.sessions,
                                    &self.state.sidebar_archived_employees,
                                    self.boss_ui.working.contains(id),
                                )
                                && self.sidebar_employee_avatar_ready(*id)
                        });
                    append_sidebar_ungrouped_roster(&mut rows, &planning_ids, employees);
                    continue;
                }

                if !planning_ids.is_empty() {
                    collapsed_members
                        .entry(SidebarGroup::Planning)
                        .or_insert_with(Vec::new)
                        .extend(planning_ids.iter().copied());
                }
                append_sidebar_planning_group(
                    &mut rows,
                    &planning_ids,
                    self.sidebar_collapsed_groups
                        .contains(&SidebarGroup::Planning),
                );
                for group in [
                    SidebarGroup::Outcomes,
                    SidebarGroup::Errands,
                    SidebarGroup::Waiting,
                    SidebarGroup::Employees,
                ] {
                    let shown = |id: &&Uuid| {
                        self.sidebar_employee_group(**id) == group
                            && !self.sidebar_task_archiving(*id)
                            && sidebar_employee_shown(
                                id,
                                &self.state.sessions,
                                &self.state.sidebar_archived_employees,
                                self.boss_ui.working.contains(id),
                            )
                    };
                    let mut active: Vec<_> = self
                        .boss_ui
                        .active
                        .get(key)
                        .into_iter()
                        .flatten()
                        .filter(shown)
                        .copied()
                        .collect();
                    let mut idle: Vec<_> = self
                        .boss_ui
                        .recent
                        .get(key)
                        .into_iter()
                        .flatten()
                        .filter(|id| !self.boss_ui.working.contains(id))
                        .filter(shown)
                        .copied()
                        .collect();
                    if !active.is_empty() || !idle.is_empty() {
                        collapsed_members
                            .entry(group)
                            .or_default()
                            .extend(active.iter().chain(idle.iter()).copied());
                    }
                    let group_collapsed = self.sidebar_group_collapsed(group);
                    // Member rows paint only while the group is expanded —
                    // a folded roster keeps its header aggregates while a
                    // face renders. An expanded member holds its row out
                    // until its avatar raster lands or the wait lapses, so
                    // a new face never letter-flashes on appearance.
                    if !group_collapsed {
                        active.retain(|id| self.sidebar_employee_avatar_ready(*id));
                        idle.retain(|id| self.sidebar_employee_avatar_ready(*id));
                    }
                    append_sidebar_employee_group(
                        &mut rows,
                        group,
                        *key,
                        &active,
                        &idle,
                        group_collapsed,
                        self.sidebar_employee_reveals(group)
                            .get(key)
                            .copied()
                            .unwrap_or(0),
                    );
                }
            }
            let mut counsel_rows = self
                .boss_ui
                .hosts
                .iter()
                .copied()
                .filter(|key| self.counsel_enabled_on(*key))
                .map(SidebarRow::Counsel)
                .peekable();
            if counsel_rows.peek().is_some()
                && rows[boss_rows_start..].iter().any(|row| match row {
                    SidebarRow::Employee(_) => true,
                    SidebarRow::Header(group) => group.is_employee_group(),
                    _ => false,
                })
            {
                rows.push(SidebarRow::GroupSpacer);
            }
            rows.extend(counsel_rows);
            rows.push(SidebarRow::GroupSpacer);
        }

        let mut rushed_ids = Vec::new();
        let mut pinned = Vec::new();
        sorted_sessions.retain(|&session| {
            if self.session_is_rushed(session.id) {
                rushed_ids.push(session.id);
            } else if session.pinned_at.is_some() {
                pinned.push(session);
            } else {
                return true;
            }
            false
        });
        // Pinned tasks keep activity order independently of the sidebar preference.
        pinned.sort_by_key(|session| std::cmp::Reverse(sidebar_session_timestamp(session)));
        order_sidebar_task_groups(&mut rushed_ids, roots);
        let rushed_collapsed = self
            .sidebar_collapsed_groups
            .contains(&SidebarGroup::Rushed);
        append_sidebar_group_rows(
            &mut rows,
            SidebarGroup::Rushed,
            &rushed_ids,
            rushed_collapsed,
            None,
        );
        if rushed_collapsed && !rushed_ids.is_empty() {
            collapsed_members.insert(SidebarGroup::Rushed, rushed_ids);
        }
        let pinned_start = rows.len();
        self.append_sidebar_older_tasks_group(
            &mut rows,
            &mut collapsed_members,
            SidebarGroup::Pinned,
            &pinned,
            now,
            roots,
        );
        let pinned_end = rows.len();
        let mut landed = Vec::new();
        if self.state.sidebar_show_landed {
            sorted_sessions.retain(|&session| {
                if let Some(recency) = sidebar_landed_recency(session) {
                    landed.push((std::cmp::Reverse(recency), session));
                    false
                } else {
                    true
                }
            });
            landed.sort_unstable_by_key(|(recency, session)| (*recency, session.id));
        }
        let landed = landed
            .into_iter()
            .map(|(_, session)| session)
            .collect::<Vec<_>>();
        self.append_sidebar_older_tasks_group(
            &mut rows,
            &mut collapsed_members,
            SidebarGroup::Landed,
            &landed,
            now,
            roots,
        );
        let latest_unpinned = sorted_sessions.first().map(|session| session.id);

        match self.state.sidebar_grouping {
            SidebarGrouping::Date => {
                // Dormant sessions leave the ordinary groups entirely — the
                // Dormant section at the end is their only row. Ordering
                // within it keeps the preference's sort.
                let mut dormant_sessions = Vec::new();
                sorted_sessions.retain(|&session| {
                    if dormant_set.contains(&session.id) {
                        dormant_sessions.push(session);
                        false
                    } else {
                        true
                    }
                });
                let grouped_sessions = date_sidebar_groups(&sorted_sessions, dates, roots);
                for date_group in SessionDateGroup::ALL {
                    let group = SidebarGroup::Date(date_group);
                    let collapsed = self.sidebar_collapsed_groups.contains(&group);
                    append_sidebar_group_rows(
                        &mut rows,
                        group,
                        &grouped_sessions[date_group.index()],
                        collapsed,
                        None,
                    );
                    if collapsed {
                        collapsed_members
                            .insert(group, grouped_sessions[date_group.index()].clone());
                    }
                }
                self.append_sidebar_older_tasks_group(
                    &mut rows,
                    &mut collapsed_members,
                    SidebarGroup::Dormant,
                    &dormant_sessions,
                    now,
                    roots,
                );
            }
            SidebarGrouping::Project => {
                let projectless_root = crate::projectless::workspace_root();
                let projectless_project_ids = self
                    .state
                    .projects
                    .iter()
                    .filter(|project| {
                        sidebar_project_is_projectless(project, projectless_root.as_deref())
                    })
                    .map(|project| project.id)
                    .collect::<HashSet<_>>();
                for (group, sessions) in project_sidebar_groups(
                    &sorted_sessions,
                    &projectless_project_ids,
                    &sessions::starred_project_ids(&self.state.projects),
                ) {
                    let collapsed = self.sidebar_collapsed_groups.contains(&group);
                    if collapsed {
                        collapsed_members.insert(group, sessions.clone());
                    }
                    let (mut live, dormant) = sessions
                        .iter()
                        .copied()
                        .partition::<Vec<_>, _>(|id| !dormant_set.contains(id));
                    order_sidebar_task_groups(&mut live, roots);
                    let revealed_extra_sessions = self
                        .sidebar_project_reveal_counts
                        .get(&group)
                        .copied()
                        .unwrap_or_default();
                    let revealed_dormant_sessions = self
                        .sidebar_project_dormant_reveals
                        .get(&group)
                        .copied()
                        .unwrap_or_default();
                    let (mut visible_sessions, fold) = visible_group_rows(
                        &live,
                        &dormant,
                        SIDEBAR_PROJECT_DEFAULT_VISIBLE,
                        revealed_extra_sessions,
                        revealed_dormant_sessions,
                    );
                    // Keep the dormant reveal count tied to the original
                    // recency window, then group the rows it actually reveals.
                    let live_count = live.len().min(
                        SIDEBAR_PROJECT_DEFAULT_VISIBLE.saturating_add(revealed_extra_sessions),
                    );
                    order_sidebar_task_groups(&mut visible_sessions[live_count..], roots);
                    append_sidebar_group_rows(&mut rows, group, &visible_sessions, collapsed, fold);
                }
            }
        }

        let has_session_header = rows.iter().any(|row| {
            matches!(row, SidebarRow::Header(group) if !matches!(group, SidebarGroup::Landed | SidebarGroup::Terminals | SidebarGroup::Deliverables | SidebarGroup::Planning | SidebarGroup::Errands | SidebarGroup::Outcomes | SidebarGroup::Waiting | SidebarGroup::Employees))
        });
        if !has_session_header {
            // Keep the header actions visible while there is no history.
            let group = match self.state.sidebar_grouping {
                SidebarGrouping::Date => SidebarGroup::Date(SessionDateGroup::Today),
                SidebarGrouping::Project => {
                    let projectless_root = crate::projectless::workspace_root();
                    self.focused_project_id()
                        .or(self.state.selected_project)
                        .and_then(|project_id| {
                            self.state
                                .projects
                                .iter()
                                .find(|project| project.id == project_id)
                        })
                        .or_else(|| self.state.projects.first())
                        .map(|project| {
                            if sidebar_project_is_projectless(project, projectless_root.as_deref())
                            {
                                SidebarGroup::Projectless
                            } else {
                                SidebarGroup::Project(project.id)
                            }
                        })
                        .unwrap_or(SidebarGroup::Projectless)
                }
            };
            rows.push(SidebarRow::Header(group));
        }
        let sticky_task = if matches!(
            rows.get(pinned_start + 1..pinned_end)
                .and_then(|rows| rows.first()),
            Some(SidebarRow::Session(_))
        )
        {
            latest_unpinned.and_then(|id| {
                let task = pinned_end
                    + rows[pinned_end..]
                        .iter()
                        .position(|row| *row == SidebarRow::Session(id))?;
                let header = sidebar_row_group_header(&rows, task)?;
                Some(SidebarStickyTask {
                    pinned_start,
                    pinned_end,
                    header,
                    task,
                })
            })
        } else {
            None
        };
        (rows, collapsed_members, deliverables_unread, sticky_task)
    }

    /// Keep the virtualized list in sync with the current row snapshot.
    /// Rows are cheap values, so only the changed middle is spliced,
    /// preserving scroll position and measured heights across unrelated churn
    /// (e.g. the active session's `updated_at` bumping on every stream tick).
    fn sync_sidebar_rows(&self, rows: &[SidebarRow]) {
        let mut cached = self.sidebar_row_cache.borrow_mut();
        if cached.as_slice() == rows {
            return;
        }
        if cached.is_empty() {
            self.sidebar_list_state.reset_with_uniform_height(
                rows.len(),
                px(NavigationRow::STANDARD.step(self.state.ui_font_size)),
            );
            // The offset persisted at quit can only land once rows exist.
            if let Some(offset) = self.pending_sidebar_scroll.take() {
                self.sidebar_list_state.scroll_to(offset);
            }
        } else {
            splice_sidebar_rows(
                self.state.ui_font_size,
                &self.sidebar_list_state,
                &cached,
                rows,
            );
        }
        *cached = rows.to_vec();
        self.sidebar_active_row.set(None);
    }

    /// The first not-busy session at or below `position` in the current
    /// sidebar order, wrapping to the top. `position` is the row index the
    /// just-archived session occupied, so the row that followed it now sits
    /// there. Dormant sessions are skipped — an archive landing never parks
    /// selection on a shelved task.
    pub(super) fn next_sidebar_session_from_row(&self, position: usize) -> Option<Uuid> {
        let rows = self.sidebar_rows_cached();
        next_sidebar_session_in_rows(&rows, position, |session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .is_some_and(|session| !session.is_busy() && !self.session_dormant_now(session))
        })
    }

    /// ⌘-click toggles a row without changing the active surface. The current
    /// task can only join the batch through ⌘⇧-click range selection; a
    /// subsequent ⌘-click can remove it. The clicked row becomes the range
    /// anchor even when the toggle removes it.
    pub(super) fn toggle_sidebar_multi_selection(
        &mut self,
        member: SidebarSelection,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_multi_selection.remove(&member)
            && Some(member) != self.state.selected_session.map(SidebarSelection::Session)
        {
            self.sidebar_multi_selection.insert(member);
        }
        self.sidebar_multi_selection_anchor = Some(member);
        cx.notify();
    }

    /// ⌘⇧-click: grow the multi-selection to cover every selectable row
    /// between the anchor and `member` in the current sidebar order — task
    /// and deliverable rows alike. The anchor is the last row a modified
    /// click touched while a selection exists, then the selected deliverable
    /// or task, and finally the clicked row itself.
    pub(super) fn extend_sidebar_multi_selection(
        &mut self,
        member: SidebarSelection,
        cx: &mut Context<Self>,
    ) {
        let rows = self.sidebar_rows_cached();
        let anchor = (!self.sidebar_multi_selection.is_empty())
            .then_some(self.sidebar_multi_selection_anchor)
            .flatten();
        let selected_deliverable = self
            .boss_ui
            .command_deliverable
            .map(|(key, id)| SidebarSelection::Deliverable(key, id));
        let Some(range) = sidebar_multi_selection_range(
            &rows,
            anchor,
            selected_deliverable,
            self.pending_session_activation
                .map(|pending| pending.session_id)
                .or(self.state.selected_session),
            member,
        ) else {
            return;
        };
        for row in range {
            if let Some(member) = sidebar_row_selection(row) {
                self.sidebar_multi_selection.insert(member);
            }
        }
        self.sidebar_multi_selection_anchor = Some(member);
        cx.notify();
    }

    /// Any unmodified left click and bare Escape land here; an empty set
    /// clears for free.
    pub(super) fn clear_sidebar_multi_selection(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_multi_selection.is_empty() {
            return;
        }
        self.sidebar_multi_selection.clear();
        self.sidebar_multi_selection_anchor = None;
        cx.notify();
    }

    /// The multi-selection's task members in sidebar row order — the batch
    /// a row menu or session shortcut acts on. Members hidden by a folded
    /// group or an unrevealed "show more" window follow in session order:
    /// the set's contract is whole-set, not visible-rows-only.
    pub(super) fn sidebar_multi_selection_targets(&self) -> Vec<Uuid> {
        if self.sidebar_multi_selection.is_empty() {
            return Vec::new();
        }
        let rows = self.sidebar_rows_cached();
        let mut targets: Vec<Uuid> = rows
            .iter()
            .filter_map(|row| {
                sidebar_row_session_id(row).filter(|session_id| {
                    self.sidebar_multi_selection
                        .contains(&SidebarSelection::Session(*session_id))
                })
            })
            .collect();
        for session in &self.state.sessions {
            if self
                .sidebar_multi_selection
                .contains(&SidebarSelection::Session(session.id))
                && !targets.contains(&session.id)
            {
                targets.push(session.id);
            }
        }
        targets
    }

    /// The multi-selection's deliverable members in sidebar row order — the
    /// batch a deliverable row menu or a lifecycle chord acts on. A member
    /// behind the group's "Show more" cap or dormant fold still belongs
    /// while its record stays listed, matching the task set's contract.
    pub(super) fn sidebar_deliverable_multi_selection_targets(
        &self,
    ) -> Vec<(waku_client::DaemonKey, Uuid)> {
        if self.sidebar_multi_selection.is_empty() {
            return Vec::new();
        }
        let rows = self.sidebar_rows_cached();
        let mut targets: Vec<(waku_client::DaemonKey, Uuid)> = rows
            .iter()
            .filter_map(|row| match sidebar_row_selection(row) {
                Some(member @ SidebarSelection::Deliverable(key, id))
                    if self.sidebar_multi_selection.contains(&member) =>
                {
                    Some((key, id))
                }
                _ => None,
            })
            .collect();
        for (key, state) in &self.boss_ui.states {
            for deliverable in &state.deliverables {
                let member = SidebarSelection::Deliverable(*key, deliverable.id);
                // Archived and plan-document records never list in the
                // sidebar, so they cannot stay in the batch once a member
                // leaves the visible set through another client.
                if deliverable.archived_at.is_none()
                    && deliverable.plan_id.is_none()
                    && self.sidebar_multi_selection.contains(&member)
                    && !targets.contains(&(*key, deliverable.id))
                {
                    targets.push((*key, deliverable.id));
                }
            }
        }
        targets
    }

    pub(super) fn finish_sidebar_member(&mut self, member: SidebarSelection) {
        self.sidebar_multi_selection.remove(&member);
        if self.sidebar_multi_selection.is_empty()
            || self.sidebar_multi_selection_anchor == Some(member)
        {
            self.sidebar_multi_selection_anchor = None;
        }
    }

    /// Row menus own the click until dismissal. Copy and cancellation leave
    /// the selection alone, and mutations retire each successful member.
    pub(super) fn sidebar_multi_selection_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left
            && !event.modifiers.secondary(cx)
            && !self.sidebar_multi_selection.is_empty()
            && !self.menus.borrow().iter().any(|(id, menu)| {
                (id.starts_with("session-") || id.starts_with("deliverable-")) && menu.is_open()
            })
        {
            self.clear_sidebar_multi_selection(cx);
        }
    }

    fn sidebar_row(
        &self,
        index: usize,
        rows: &[SidebarRow],
        reveal_on_activation: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = rows.get(index) else {
            return div().into_any_element();
        };
        // The group-local Option arm: which header this row belongs to, and
        // whether that header's engagement is live. Member rows of the armed
        // group render exactly as if Option were held.
        let group_header = sidebar_row_group_header(rows, index);
        let engaged = self.sidebar_group_alt_engagement(rows);
        let row_alt = engaged.is_some_and(|alt| Some(alt.row) == group_header);
        let element = match *row {
            SidebarRow::Search => self.render_sidebar_search(window, cx).into_any_element(),
            SidebarRow::Projects => self.render_sidebar_projects(window, cx).into_any_element(),
            SidebarRow::Inbox => self.render_sidebar_inbox(window, cx).into_any_element(),
            SidebarRow::BossShowMore(key) => {
                self.render_boss_employee_show_more(key, SidebarGroup::Outcomes, cx)
            }
            SidebarRow::ErrandsShowMore(key) => {
                self.render_boss_employee_show_more(key, SidebarGroup::Errands, cx)
            }
            SidebarRow::EmployeesShowMore(key) => {
                self.render_boss_employee_show_more(key, SidebarGroup::Employees, cx)
            }
            SidebarRow::Boss(key) => self.render_boss_sidebar_row(key, cx),
            SidebarRow::BossRequest(id) => self.render_boss_request_row(id, cx),
            SidebarRow::Counsel(key) => self.render_counsel_sidebar_row(key, cx),
            SidebarRow::Planning(session_id) => {
                let shortcut_index = (self.sidebar_shortcut_hints
                    && self.sidebar_multi_selection.is_empty())
                .then(|| {
                    sidebar_shortcut_target_ids(rows)
                        .take(SIDEBAR_SHORTCUT_TARGET_COUNT)
                        .position(|candidate| candidate == session_id)
                })
                .flatten();
                self.render_boss_planning_row(session_id, shortcut_index, reveal_on_activation, cx)
            }
            SidebarRow::Employee(id) => self.render_boss_employee_row(id, row_alt, cx),
            SidebarRow::Deliverable(key, id) => self.render_sidebar_deliverable_row(key, id, cx),
            SidebarRow::Header(group) => {
                // The header actions belong to the session history — the
                // Terminals and Recent deliverables groups sit above it but never
                // carry them.
                let first = !matches!(group, SidebarGroup::Terminals | SidebarGroup::Deliverables | SidebarGroup::Planning | SidebarGroup::Errands | SidebarGroup::Outcomes | SidebarGroup::Waiting | SidebarGroup::Employees)
                    && !rows[..index].iter().any(|row| {
                        matches!(row, SidebarRow::Header(other) if !matches!(other, SidebarGroup::Terminals | SidebarGroup::Deliverables | SidebarGroup::Planning | SidebarGroup::Errands | SidebarGroup::Outcomes | SidebarGroup::Waiting | SidebarGroup::Employees))
                    });
                self.render_sidebar_group_header(
                    group,
                    index,
                    sidebar_group_header_occurrence(rows, index),
                    row_alt,
                    first,
                    cx,
                )
                .into_any_element()
            }
            SidebarRow::Session(session_id) => {
                let shortcut_index = (self.sidebar_shortcut_hints
                    && self.sidebar_multi_selection.is_empty())
                .then(|| {
                    sidebar_shortcut_target_ids(rows)
                        .take(SIDEBAR_SHORTCUT_TARGET_COUNT)
                        .position(|candidate| candidate == session_id)
                })
                .flatten();
                let connections = sidebar_task_group_connections(
                    rows,
                    index,
                    session_id,
                    &self.sidebar_task_group_roots.borrow(),
                );
                self.render_sidebar_session_item(
                    session_id,
                    shortcut_index,
                    row_alt,
                    reveal_on_activation,
                    connections,
                    cx,
                )
            }
            SidebarRow::Terminal(terminal_id) => self
                .render_sidebar_terminal_item(terminal_id, cx)
                .into_any_element(),
            SidebarRow::ShowMore(group) => self
                .render_sidebar_show_more(group, false, cx)
                .into_any_element(),
            SidebarRow::ShowDormant(group) => self
                .render_sidebar_show_more(group, true, cx)
                .into_any_element(),
            SidebarRow::ShowOlderTasks(group, count) => self
                .render_sidebar_show_older_tasks(group, count, cx)
                .into_any_element(),
            SidebarRow::GroupSpacer => div()
                .w_full()
                .h(px(SIDEBAR_GROUP_SPACER_HEIGHT))
                .into_any_element(),
            SidebarRow::CollapsibleGroupSpacer { collapsed } => div()
                .w_full()
                .h(px(if collapsed {
                    SIDEBAR_GROUP_HEADER_BOTTOM_GAP
                } else {
                    SIDEBAR_GROUP_SPACER_HEIGHT
                }))
                .into_any_element(),
        };
        // While a mouse activation is live, any row outside the armed group ends it
        // on entry — the arm survives only inside the group's own header and
        // member rows. A keyboard engagement ignores the pointer entirely.
        if engaged.is_some_and(|alt| !alt.sticky && Some(alt.row) != group_header) {
            return div()
                .id(SharedString::from(format!("sidebar-alt-clear-{index}")))
                .size_full()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.sidebar_group_alt_pointer_enter(*hovered, cx);
                }))
                .child(element)
                .into_any_element();
        }
        element
    }

    fn render_sidebar_group_header(
        &self,
        group: SidebarGroup,
        index: usize,
        occurrence: usize,
        alt_active: bool,
        first: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let collapsed = self.sidebar_group_collapsed(group);
        let employee_group = group.is_employee_group();
        // A folded group keeps its hidden rows' unread signal: the same dot a
        // session or terminal row earns for an unseen completion surfaces on
        // the header. Pinned terminals stay visible through the fold, so they
        // report for themselves and are left out of the count.
        let has_unread = collapsed
            && match group {
                SidebarGroup::Terminals => {
                    self.unseen_terminal_completions.iter().any(|terminal_id| {
                        self.terminal_records
                            .get(terminal_id)
                            .is_some_and(|record| !record.pinned)
                            && !self.terminal_is_active_surface(*terminal_id)
                            && self
                                .right_panel_terminals
                                .get(terminal_id)
                                .is_some_and(|terminal| {
                                    let terminal = terminal.read(cx);
                                    !terminal.command_running()
                                        && terminal.last_command_exit() == Some(0)
                                })
                    })
                }
                // The employee groups' dot answers only to the boss-flagged
                // attention set — an ordinary finished turn is not unread,
                // so `unseen_completions` never feeds it.
                SidebarGroup::Errands
                | SidebarGroup::Outcomes
                | SidebarGroup::Waiting
                | SidebarGroup::Employees => self
                    .sidebar_collapsed_group_members
                    .borrow()
                    .get(&group)
                    .is_some_and(|members| {
                        members
                            .iter()
                            .any(|session_id| self.boss_ui.attention.contains(session_id))
                    }),
                SidebarGroup::Deliverables => self.sidebar_deliverables_unread.get(),
                _ => self
                    .sidebar_collapsed_group_members
                    .borrow()
                    .get(&group)
                    .is_some_and(|members| {
                        members.iter().any(|session_id| {
                            self.state.unseen_completions.contains_key(session_id)
                                && self.state.sessions.iter().any(|session| {
                                    session.id == *session_id
                                        && session.status == SessionStatus::Idle
                                })
                        })
                    }),
            };
        // A folded employee or planning group whose hidden members include
        // work in flight wears the spinner those rows would carry. Employee
        // progress lives on the boss roster; a planning session's lives on
        // the session itself. The live roster includes queued employees,
        // whose header uses the hourglass instead of the running spinner.
        let has_working = collapsed
            && match group {
                SidebarGroup::Errands
                | SidebarGroup::Outcomes
                | SidebarGroup::Waiting
                | SidebarGroup::Employees => self
                    .sidebar_collapsed_group_members
                    .borrow()
                    .get(&group)
                    .is_some_and(|members| {
                        members.iter().any(|session_id| {
                            self.boss_ui.working.contains(session_id)
                                && !self.boss_ui.queued.contains_key(session_id)
                        })
                    }),
                SidebarGroup::Planning => self
                    .sidebar_collapsed_group_members
                    .borrow()
                    .get(&group)
                    .is_some_and(|members| {
                        members.iter().any(|member| {
                            self.state.sessions.iter().any(|session| {
                                session.id == *member
                                    && matches!(
                                        session.status,
                                        SessionStatus::Connecting | SessionStatus::Working
                                    )
                            })
                        })
                    }),
                _ => false,
            };
        let queued_count = if collapsed && employee_group {
            self.sidebar_collapsed_group_members
                .borrow()
                .get(&group)
                .map_or(0, |members| {
                    members
                        .iter()
                        .filter(|session_id| self.boss_ui.queued.contains_key(session_id))
                        .count()
                })
        } else {
            0
        };
        let header_status = sidebar_group_header_status(has_unread, has_working, queued_count);
        let status_indicator = match header_status {
            SidebarGroupHeaderStatus::None => None,
            SidebarGroupHeaderStatus::Working => Some(motion::spin_slow(icon(
                "icons/loader-circle.svg",
                12.0,
                theme.accent,
            ))),
            SidebarGroupHeaderStatus::Queued => {
                Some(icon("icons/hourglass.svg", 12.0, theme.text_secondary).into_any_element())
            }
            SidebarGroupHeaderStatus::Unread => Some(
                div()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(theme.info)
                    .into_any_element(),
            ),
        };
        // A folded employee group wears its hidden members' faces on the
        // second line — up to four faces — and counts the rest beside them.
        let member_strip = (collapsed && employee_group)
            .then(|| {
                self.sidebar_collapsed_group_members
                    .borrow()
                    .get(&group)
                    .filter(|members| !members.is_empty())
                    .map(|members| self.render_employee_avatar_strip(members, cx))
            })
            .flatten();
        let group_key = group.element_key();
        // Repeated employee-section headers each get their own hover group,
        // element ids, and focus handles — a second boss's matching section
        // must not share them, or hover reveals and keyboard focus leak
        // across sections.
        let group_name =
            SharedString::from(format!("sidebar-group-header-{group_key}-{occurrence}"));
        let header_focus = self
            .sidebar_group_header_focuses
            .borrow_mut()
            .entry((group, occurrence))
            .or_insert_with(|| cx.focus_handle())
            .clone();
        // A compose affordance only exists where it can create something —
        // the Deliverables group's hover action is its "view all" button.
        let compose_group = matches!(
            group,
            SidebarGroup::Project(_) | SidebarGroup::Projectless | SidebarGroup::Terminals
        );
        let show_group_icon = compose_group || group == SidebarGroup::Deliverables;
        let project_is_projectless = match group {
            SidebarGroup::Project(project_id) => self
                .state
                .projects
                .iter()
                .find(|project| project.id == project_id)
                .is_some_and(Project::is_projectless),
            _ => false,
        };
        let group_icon = match group {
            SidebarGroup::Projectless => "icons/chat.svg",
            SidebarGroup::Terminals => "icons/terminal-prompt.svg",
            SidebarGroup::Project(_) if project_is_projectless => "icons/chat.svg",
            SidebarGroup::Project(project_id)
                if self
                    .state
                    .projects
                    .iter()
                    .any(|project| project.id == project_id && project.temporary) =>
            {
                // A temporary project keeps the clock badge whether the
                // group is expanded or not — the ephemeral mark outranks
                // the folder's open state.
                "icons/folder-clock.svg"
            }
            SidebarGroup::Project(project_id)
                if self
                    .state
                    .projects
                    .iter()
                    .any(|project| project.id == project_id && project.is_friends()) =>
            {
                // The pooled friend-deliveries group — the friends glyph
                // instead of a folder; each row names its sender.
                "icons/friends.svg"
            }
            SidebarGroup::Project(project_id)
                if self.state.projects.iter().any(|project| {
                    project.id == project_id && project.friend_peer_id.is_some()
                }) =>
            {
                "icons/user-round.svg"
            }
            SidebarGroup::Deliverables => "icons/file-clip.svg",
            _ if collapsed => "icons/folder.svg",
            _ => "icons/folder-open.svg",
        };
        let label = match group {
            SidebarGroup::Rushed => tr!("sidebar.rushed"),
            SidebarGroup::Pinned => tr!("sidebar.pinned"),
            SidebarGroup::Terminals => tr!("sidebar.terminals"),
            SidebarGroup::Dormant => tr!("sidebar.dormant"),
            SidebarGroup::Landed => tr!("sidebar.landed"),
            SidebarGroup::Deliverables => tr!("sidebar.recent_deliverables"),
            SidebarGroup::Planning => tr!("phase.planning"),
            SidebarGroup::Outcomes => "Building".into(),
            SidebarGroup::Errands => "Helping".into(),
            SidebarGroup::Waiting => "Waiting".into(),
            SidebarGroup::Employees => "Employees".into(),
            SidebarGroup::Date(group) => group.label(),
            SidebarGroup::Project(_) if project_is_projectless => tr!("sidebar.chats"),
            SidebarGroup::Project(project_id) => self
                .state
                .projects
                .iter()
                .find(|project| project.id == project_id)
                .map(Project::display_name)
                .unwrap_or_else(|| tr!("project.no_project_name")),
            SidebarGroup::Projectless => tr!("sidebar.chats"),
        };
        let collapsed_count = (collapsed
            && matches!(group, SidebarGroup::Terminals | SidebarGroup::Deliverables))
        .then(|| {
            self.sidebar_collapsed_group_members
                .borrow()
                .get(&group)
                .map_or(0, Vec::len)
        })
        .filter(|count| *count > 0);
        let folder_missing =
            matches!(group, SidebarGroup::Project(id) if self.missing_projects.contains(&id));
        let project_starred = matches!(group, SidebarGroup::Project(id) if self
            .state
            .projects
            .iter()
            .any(|project| project.id == id && project.starred));
        // Remote projects carry their host's name — and an offline or
        // needs-auth marker while that host is disconnected — so the merged
        // catalog never hides which machine a row belongs to. The marker is
        // the retry affordance: activating it runs a user-initiated connect
        // that may raise the ssh prompt.
        let host_badge = match group {
            SidebarGroup::Project(project_id) => match self.project_host(project_id) {
                waku_client::DaemonKey::Remote(host) => {
                    self.remote_host_name(host).map(|name| (host, name))
                }
                waku_client::DaemonKey::Local => None,
            },
            _ => None,
        };
        let updated_chevron = matches!(
            group,
            SidebarGroup::Date(_)
                | SidebarGroup::Planning
                | SidebarGroup::Outcomes
                | SidebarGroup::Errands
                | SidebarGroup::Waiting
                | SidebarGroup::Employees
                | SidebarGroup::Rushed
                | SidebarGroup::Pinned
                | SidebarGroup::Terminals
                | SidebarGroup::Dormant
                | SidebarGroup::Landed
                | SidebarGroup::Deliverables
        )
        .then(|| {
            icon("icons/chevron-down.svg", 14.0, theme.text_secondary)
                .when(collapsed, |icon| {
                    icon.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.75)))
                })
                .invisible()
                .group_hover(group_name.clone(), |icon| icon.visible())
        });
        let compose = compose_group.then(|| {
            let compose_focus = self
                .sidebar_group_compose_focuses
                .borrow_mut()
                .entry((group, occurrence))
                .or_insert_with(|| cx.focus_handle())
                .clone();
            div()
                .w(px(20.0))
                .h(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "sidebar-group-compose-{group_key}"
                        )))
                        .track_focus(&compose_focus)
                        .tab_index(0)
                        .tab_stop(true)
                        .w_0()
                        .h(px(22.0))
                        .overflow_hidden()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_default()
                        .opacity(0.0)
                        .group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
                        .focus_visible(|style| {
                            style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight())
                        })
                        .hover(|style| style.bg(theme.overlay))
                        .tooltip(if group == SidebarGroup::Terminals {
                            Tooltip::text_with_hint(
                                tr!("right_panel.new_terminal"),
                                ShortcutHint::action(&NewTerminal),
                            )
                        } else {
                            // ⌘N is registered to the project switcher, which
                            // propagates the chord here when no draft can take
                            // it.
                            Tooltip::text_with_hint(
                                tr!("menu.new_task"),
                                ShortcutHint::action(&NewSession)
                                    .shadowed_by(&SwitchProjectForward),
                            )
                        })
                        .child(icon("icons/compose.svg", 14.0, theme.text_secondary))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_new_task_for_sidebar_group(group, window, cx);
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.open_new_task_for_sidebar_group(group, window, cx);
                                cx.stop_propagation();
                            }
                        })),
                )
        });
        // Recent deliverables merge every boss's records into one recency
        // preview; the group's header action opens the full library on the
        // daemon that published the freshest one.
        let open_all = (group == SidebarGroup::Deliverables)
            .then(|| {
                self.boss_ui
                    .states
                    .iter()
                    .flat_map(|(key, state)| {
                        state
                            .deliverables
                            .iter()
                            .map(move |deliverable| (*key, deliverable))
                    })
                    .filter(|(_, deliverable)| deliverable.archived_at.is_none())
                    .max_by_key(|(_, deliverable)| deliverable.updated_at)
                    .map(|(key, _)| key)
            })
            .flatten()
            .map(|key| {
                let open_focus = self
                    .sidebar_group_open_focuses
                    .borrow_mut()
                    .entry((group, occurrence))
                    .or_insert_with(|| cx.focus_handle())
                    .clone();
                div()
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "sidebar-group-open-{group_key}"
                            )))
                            .track_focus(&open_focus)
                            .tab_index(0)
                            .tab_stop(true)
                            .w_0()
                            .h(px(20.0))
                            .overflow_hidden()
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_default()
                            .opacity(0.0)
                            .group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
                            .focus_visible(|style| {
                                style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight())
                            })
                            .hover(|style| style.bg(theme.overlay))
                            .aria_label(tr!("sidebar.deliverables_view_all"))
                            .tooltip(Tooltip::text(tr!("sidebar.deliverables_view_all")))
                            .child(icon("icons/brain.svg", 14.0, theme.text_secondary))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_boss_page(key, boss::BossTab::Deliverables, window, cx);
                            }))
                            .on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.open_boss_page(
                                            key,
                                            boss::BossTab::Deliverables,
                                            window,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }
                                },
                            )),
                    )
            });

        // The group-local Option control: clicking toggles the group's rows
        // as if Option were held, until the pointer leaves the group. Keyboard
        // activation pins it so the revealed controls remain reachable.
        let alt_toggle = sidebar_group_has_alt_toggle(group).then(|| {
            let alt_focus = self
                .sidebar_group_alt_focuses
                .borrow_mut()
                .entry((group, occurrence))
                .or_insert_with(|| cx.focus_handle())
                .clone();
            div()
                .w(px(20.0))
                .h(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        // Employee sections repeat once per boss, so the
                        // element id carries the row index the engagement
                        // keys on.
                        .id(SharedString::from(format!(
                            "sidebar-group-alt-{group_key}-{index}"
                        )))
                        .debug_selector(|| {
                            format!("sidebar-group-alt-eye-{group_key}-{index}")
                        })
                        .key_context(SIDEBAR_GROUP_ALT_CONTEXT)
                        .on_action(cx.listener(
                            move |this, _: &ReleaseSidebarGroupAlt, _, cx| {
                                if this
                                    .sidebar_group_alt
                                    .get()
                                    .is_some_and(|alt| alt.row == index && alt.group == group)
                                {
                                    this.clear_sidebar_group_alt(cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .track_focus(&alt_focus)
                        .tab_index(0)
                        .tab_stop(true)
                        .w_0()
                        .h(px(20.0))
                        .overflow_hidden()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_default()
                        .opacity(0.0)
                        .group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
                        .when(alt_active, |style| style.w(px(20.0)).opacity(1.0))
                        .focus_visible(|style| {
                            style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight())
                        })
                        .hover(|style| style.bg(theme.overlay))
                        .aria_label(tr!("sidebar.group_option_peek"))
                        .tooltip(Tooltip::text(tr!("sidebar.group_option_peek")))
                        .child(icon(
                            "icons/eye.svg",
                            12.0,
                            if alt_active {
                                theme.accent
                            } else {
                                theme.text_secondary
                            },
                        ))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_sidebar_group_alt(index, group, false, cx);
                        }))
                        .on_key_down(cx.listener(
                            move |this, event: &KeyDownEvent, _, cx| {
                                match event.keystroke.key.as_str() {
                                    "enter" | "space" => {
                                        this.toggle_sidebar_group_alt(index, group, true, cx);
                                        cx.stop_propagation();
                                    }
                                    "escape"
                                        if this.sidebar_group_alt.get().is_some_and(
                                            |alt| alt.row == index && alt.group == group,
                                        ) =>
                                    {
                                        this.clear_sidebar_group_alt(cx);
                                        cx.stop_propagation();
                                    }
                                    _ => {}
                                }
                            },
                        )),
                )
        });
        // The Terminals and Recent deliverables groups read as action rows —
        // they match the New Task and Search rows' metrics: height, padding,
        // icon box, gap, and regular label weight. Every other group keeps
        // the section-header styling.
        let action_row = matches!(group, SidebarGroup::Terminals | SidebarGroup::Deliverables);
        let order_entry = sidebar_project_order_entry(group);
        let reorderable_group = order_entry.is_some()
            && self.state.sidebar_grouping == SidebarGrouping::Project
            && self.state.sidebar_project_ordering == SidebarProjectOrdering::Manual;
        let reorder_weak = cx.entity().downgrade();
        let drag_title = SharedString::from(label.clone());
        let drop_highlight = theme.overlay_strong;
        let header = session_group_header(
            &theme,
            // Use the same height as the virtual list, including compact roster labels.
            sidebar_header_height(group),
        )
        .id(SharedString::from(format!(
            "sidebar-group-toggle-{group_key}-{occurrence}"
        )))
        .debug_selector(|| format!("sidebar-group-toggle-{group_key}-{occurrence}"))
        .track_focus(&header_focus)
        .tab_index(0)
        .tab_group()
        .tab_stop(true)
        .group(group_name)
        .relative()
        .w_full()
        .rounded(px(8.0))
        .cursor_default()
        .when(reorderable_group, |element| {
            element.tooltip(Tooltip::text(tr!("sidebar.project_reorder_hint")))
        })
        .when(action_row, |element| {
            element
                .px(px(4.0 + SIDEBAR_ROW_HIGHLIGHT_OUTSET))
                .rounded(px(9.0))
                .ui_text(TextRole::Action)
        })
        .when(
            employee_group || group == SidebarGroup::Deliverables,
            |element| {
                element
                    .pr(px(SIDEBAR_ROW_PADDING))
                    .gap(px(BOSS_SIDEBAR_ROW_GAP))
            },
        )
        // The boss-section groups' headers indent to the same column their
        // rows use — they read as nested under the boss block.
        .when(
            employee_group || group == SidebarGroup::Planning,
            |element| {
                element
                    .pl(px(SIDEBAR_GROUP_CHILD_PADDING))
                    .ui_text(TextRole::Group)
            },
        )
        .focus_visible(|style| style.bg(theme.focus_highlight()))
        .hover(|style| style.bg(theme.sidebar_item_background))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(22.0))
                .flex()
                .items_center()
                .gap(px(if action_row {
                    8.0
                } else {
                    SIDEBAR_GROUP_ICON_GAP
                }))
                .when(show_group_icon, |element| {
                    if action_row {
                        element.child(
                            div()
                                .size(px(20.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(group_icon, 16.0, theme.text_secondary)),
                        )
                    } else {
                        element.child(icon(
                            group_icon,
                            SIDEBAR_GROUP_ICON_WIDTH,
                            theme.text_secondary,
                        ))
                    }
                })
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .when(action_row, |element| element.items_baseline().gap(px(4.0)))
                        .child(div().min_w_0().truncate().child(label))
                        .when_some(collapsed_count, |element, count| {
                            element.child(
                                div()
                                    .flex_none()
                                    .relative()
                                    .top(px(-1.0))
                                    .text_size(sp(12.0))
                                    .text_color(theme.text_tertiary)
                                    .child(format!("{count}")),
                            )
                        })
                        .when(project_starred, |element| {
                            element.child(div().flex_none().child(icon(
                                "icons/star-filled.svg",
                                11.0,
                                theme.text_secondary,
                            )))
                        })
                        .when(folder_missing, |element| {
                            element.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "sidebar-missing-{group_key}"
                                    )))
                                    .flex_none()
                                    .tooltip(Tooltip::text(tr!("project.folder_missing")))
                                    .child(icon("icons/alert.svg", 11.0, theme.warning)),
                            )
                        })
                        .when_some(host_badge, |element, badge| {
                            let (host, name) = badge;
                            if self.remote_host_connected(host) {
                                return element.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme.text_tertiary)
                                        .child(format!("· {name}")),
                                );
                            }
                            let state_label = if self.needs_auth_hosts.contains(&host) {
                                tr!("sidebar.needs_auth")
                            } else {
                                tr!("sidebar.offline")
                            };
                            element.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "sidebar-host-connect-{group_key}"
                                    )))
                                    .tab_index(0)
                                    .flex_none()
                                    .rounded(px(4.0))
                                    .px(px(2.0))
                                    .cursor_default()
                                    .text_color(theme.text_tertiary)
                                    .hover(|style| {
                                        style.bg(theme.overlay).text_color(theme.text_secondary)
                                    })
                                    .focus_visible(|style| style.text_color(theme.accent))
                                    .tooltip(Tooltip::text(tr!("daemon.reconnect")))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.use_remote_host(host, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, event: &KeyDownEvent, _, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.use_remote_host(host, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(format!("· {name} · {state_label}")),
                            )
                        })
                        .when_some(updated_chevron, |element, chevron| {
                            element.child(chevron.when(action_row, |icon| icon.self_center()))
                        }),
                )
                .child(div().flex_1()),
        )
        .when_some(compose, |element, compose| element.child(compose))
        .when_some(open_all, |element, open_all| element.child(open_all))
        .when_some(alt_toggle, |element, alt_toggle| element.child(alt_toggle))
        .when_some(status_indicator, |element, indicator| {
            if employee_group || group == SidebarGroup::Deliverables {
                element.child(Self::sidebar_status_slot(indicator).debug_selector(|| {
                    format!("sidebar-group-status-{group_key}-{occurrence}")
                }))
            } else {
                element.child(
                    div()
                        .flex_none()
                        .size(px(12.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(indicator),
                )
            }
        })
        .when(first, |element| {
            element.child(self.render_sidebar_header_actions(cx))
        })
        .when(reorderable_group, |element| {
            let entry = order_entry.expect("reorderable group has an order entry");
            let drop_weak = reorder_weak;
            element
                .on_drag(
                    SidebarProjectDrag {
                        entry,
                        title: drag_title.clone(),
                    },
                    |drag, _, _, cx| {
                        cx.new(|_| SidebarProjectDragView {
                            title: drag.title.clone(),
                        })
                    },
                )
                .drag_over::<SidebarProjectDrag>(move |style, _, _, _| style.bg(drop_highlight))
                .on_drop(move |drag: &SidebarProjectDrag, _, cx| {
                    let _ = drop_weak.update(cx, |this, cx| {
                        this.move_sidebar_project_group(drag.entry, entry, false, cx);
                    });
                })
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_sidebar_group(group, window, cx);
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "enter" | "space" => {
                    this.toggle_sidebar_group(group, window, cx);
                    cx.stop_propagation();
                }
                "left" if !collapsed => {
                    if group == SidebarGroup::Terminals {
                        this.collapse_terminals_group(cx);
                    } else {
                        this.set_sidebar_group_collapsed(group, true, cx);
                    }
                    cx.stop_propagation();
                }
                "right" if collapsed => {
                    this.toggle_sidebar_group(group, window, cx);
                    cx.stop_propagation();
                }
                "up" if reorderable_group && event.keystroke.modifiers.alt => {
                    if let Some(entry) = order_entry {
                        this.move_sidebar_project_group_by_keyboard(entry, -1, cx);
                    }
                    cx.stop_propagation();
                }
                "down" if reorderable_group && event.keystroke.modifiers.alt => {
                    if let Some(entry) = order_entry {
                        this.move_sidebar_project_group_by_keyboard(entry, 1, cx);
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
        }));

        div()
            .w_full()
            .pt(px(sidebar_header_top_gap(group)))
            .when(group == SidebarGroup::Deliverables, |row| {
                row.pb(px(SIDEBAR_GROUP_HEADER_BOTTOM_GAP))
            })
            .child(header)
            .when_some(member_strip, |element, strip| {
                element.child(
                    div()
                        .id(SharedString::from(format!(
                            "sidebar-group-members-{group_key}"
                        )))
                        .pl(px(SIDEBAR_GROUP_CHILD_PADDING))
                        .child(strip)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_sidebar_group(group, window, cx);
                        })),
                )
            })
    }

    fn open_new_task_for_sidebar_group(
        &mut self,
        group: SidebarGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_page = None;
        match group {
            SidebarGroup::Project(project_id) => self.select_project(project_id, cx),
            SidebarGroup::Projectless => self.create_projectless_session(cx),
            // The Terminals group's compose button opens a global terminal
            // in the home directory; the selection keeps its row on screen
            // whether the group is folded or not.
            SidebarGroup::Terminals => {
                if let Some(home) = dirs::home_dir()
                    && let Some(terminal_id) = self.create_terminal(home, None, None, cx)
                {
                    self.select_terminal(terminal_id, window, cx);
                }
                return;
            }
            SidebarGroup::Rushed
            | SidebarGroup::Pinned
            | SidebarGroup::Planning
            | SidebarGroup::Outcomes
            | SidebarGroup::Errands
            | SidebarGroup::Waiting
            | SidebarGroup::Employees
            | SidebarGroup::Date(_)
            | SidebarGroup::Dormant
            | SidebarGroup::Landed
            | SidebarGroup::Deliverables => return,
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }

    /// Queued employees wait together before returning to their purpose section.
    fn sidebar_employee_group(&self, id: Uuid) -> SidebarGroup {
        sidebar_purpose_group(
            self.boss_ui.employee_purposes.get(&id).copied(),
            self.boss_ui.queued.contains_key(&id),
        )
    }

    /// Whether an employee's sidebar row may paint yet. A rostered face
    /// still rendering holds its row out of the snapshot so the letter
    /// placeholder never flashes on appearance: the render is requested
    /// here and the row joins once the raster caches or the wait outlives
    /// `SIDEBAR_EMPLOYEE_AVATAR_WAIT`. Employees with no resolvable
    /// identity, and rows that have painted once, never wait.
    fn sidebar_employee_avatar_ready(&self, id: Uuid) -> bool {
        let Some(identity) = self.boss_ui.identities.get(&id) else {
            return true;
        };
        let cached = self
            .boss_avatar_cached(identity, NavigationRow::AVATAR)
            .is_some();
        match sidebar_employee_avatar_gate(
            &mut self.sidebar_employee_avatar_waits.borrow_mut(),
            &mut self.sidebar_employee_avatar_released.borrow_mut(),
            id,
            cached,
            Instant::now(),
        ) {
            SidebarEmployeeAvatarGate::Ready => true,
            SidebarEmployeeAvatarGate::Waiting { fresh } => {
                let _ = self.boss_avatar_image(identity, NavigationRow::AVATAR);
                if fresh {
                    // An exhausted render keeps its dedup mark — no job
                    // would signal for it then — so a newly armed wait
                    // edges the pump itself for its deadline.
                    signal_event_pump(&self.event_wake_tx);
                }
                false
            }
        }
    }

    /// The soonest avatar-wait deadline the pump must wake for — a row
    /// held for its face reveals on the letter fallback if its render
    /// outlives the wait.
    pub(super) fn sidebar_employee_avatar_wake_delay(&self) -> Option<Duration> {
        let now = Instant::now();
        self.sidebar_employee_avatar_waits
            .borrow()
            .values()
            .map(|deadline| deadline.saturating_duration_since(now))
            .min()
    }

    /// Release every avatar wait whose deadline passed — the pump calls
    /// this on the deadline wake and repaints when any did.
    pub(super) fn expire_sidebar_employee_avatar_waits(&self, now: Instant) -> bool {
        let mut waits = self.sidebar_employee_avatar_waits.borrow_mut();
        let due: Vec<Uuid> = waits
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        if due.is_empty() {
            return false;
        }
        let mut released = self.sidebar_employee_avatar_released.borrow_mut();
        for id in due {
            waits.remove(&id);
            released.insert(id);
        }
        true
    }

    fn sidebar_employee_reveals(
        &self,
        group: SidebarGroup,
    ) -> &HashMap<waku_client::DaemonKey, usize> {
        match group {
            SidebarGroup::Errands => &self.boss_ui.sidebar_errand_idle_visible,
            SidebarGroup::Employees => &self.boss_ui.sidebar_employee_idle_visible,
            _ => &self.boss_ui.sidebar_idle_visible,
        }
    }

    #[track_caller]
    fn render_employee_avatar_strip(&self, members: &[Uuid], cx: &Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let (faces, omitted) = collapsed_employee_avatar_strip(
            members,
            &self.boss_ui.identities,
            &self.boss_ui.expired,
        );
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .my(px(1.0))
            // Keep letter fallbacks sized for the small avatar box.
            .text_size(sp(18.0))
            .children(faces.into_iter().map(|(identity, expired)| {
                div()
                    .flex_none()
                    .when(expired, |avatar| avatar.opacity(0.35))
                    .child(self.boss_avatar(identity, SIDEBAR_COLLAPSED_GROUP_AVATAR_SIZE, cx))
            }))
            .when(omitted > 0, |strip| {
                strip.child(
                    div()
                        .flex_none()
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(tr!("sidebar.collapsed_group_members", count = omitted)),
                )
            })
    }

    fn render_boss_employee_show_more(
        &self,
        key: waku_client::DaemonKey,
        group: SidebarGroup,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        // Preview the finished employees this button will reveal, using the
        // same capped strip and expired treatment as a collapsed group.
        let members = {
            let visible = self
                .sidebar_employee_reveals(group)
                .get(&key)
                .copied()
                .unwrap_or(0);
            let no_active = self
                .boss_ui
                .active
                .get(&key)
                .into_iter()
                .flatten()
                .all(|id| {
                    self.sidebar_employee_group(*id) != group
                        || !sidebar_employee_shown(
                            id,
                            &self.state.sessions,
                            &self.state.sidebar_archived_employees,
                            self.boss_ui.working.contains(id),
                        )
                });
            let shown = sidebar_employee_idle_shown(visible, no_active);
            let idle = self
                .boss_ui
                .recent
                .get(&key)
                .into_iter()
                .flatten()
                .filter(|id| !self.boss_ui.working.contains(id))
                .filter(|id| self.sidebar_employee_group(**id) == group)
                .filter(|id| {
                    sidebar_employee_shown(
                        id,
                        &self.state.sessions,
                        &self.state.sidebar_archived_employees,
                        self.boss_ui.working.contains(id),
                    )
                });
            idle.skip(shown).copied().collect::<Vec<_>>()
        };
        let row_id = format!("boss-show-more-{}-{key:?}", group.element_key());
        div()
            .w_full()
            .h(px(SIDEBAR_SHOW_MORE_ROW_HEIGHT))
            .pl(px(SIDEBAR_GROUP_CHILD_PADDING))
            .flex()
            .items_center()
            .child(
                div()
                    .id(row_id)
                    .tab_index(0)
                    .cursor_default()
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.text_color(theme.text))
                    .aria_label(tr!("sidebar.show_more"))
                    .tooltip(Tooltip::text(tr!("sidebar.show_more")))
                    .child(self.render_employee_avatar_strip(&members, cx))
                    .on_activation(cx, move |this, _, cx| {
                        let counts = match group {
                            SidebarGroup::Errands => &mut this.boss_ui.sidebar_errand_idle_visible,
                            SidebarGroup::Employees => {
                                &mut this.boss_ui.sidebar_employee_idle_visible
                            }
                            _ => &mut this.boss_ui.sidebar_idle_visible,
                        };
                        *counts.entry(key).or_default() += SIDEBAR_PROJECT_REVEAL_BATCH;
                        this.sidebar_rows_fingerprint.set(None);
                        cx.notify();
                    }),
            )
            .into_any_element()
    }

    fn append_sidebar_older_tasks_group(
        &self,
        rows: &mut Vec<SidebarRow>,
        collapsed_members: &mut HashMap<SidebarGroup, Vec<Uuid>>,
        group: SidebarGroup,
        sessions: &[&AgentSession],
        now: u64,
        roots: &HashMap<Uuid, Uuid>,
    ) {
        let collapsed = self.sidebar_collapsed_groups.contains(&group);
        let expanded = self.sidebar_older_tasks.expanded.contains(&group);
        let min_visible = match group {
            SidebarGroup::Dormant => SIDEBAR_DORMANT_MIN_VISIBLE,
            SidebarGroup::Pinned | SidebarGroup::Landed => SIDEBAR_PINNED_MIN_VISIBLE,
            _ => 0,
        };
        let selected = self.sidebar_preview_selection();
        let (mut visible, fold) = sidebar_older_task_rows(
            sessions,
            |session| {
                if group == SidebarGroup::Landed
                    && let Some(recency) = sidebar_landed_recency(session)
                {
                    return sidebar_landed_older_task_boundary(recency);
                }
                sidebar_older_task_boundary(session, self.state.sidebar_ordering)
            },
            now,
            collapsed || expanded,
            min_visible,
            |id| self.keep_sidebar_preview_task(id, selected),
        );
        if group != SidebarGroup::Landed {
            order_sidebar_task_groups(&mut visible, roots);
        }
        append_sidebar_group_rows(rows, group, &visible, collapsed, fold);
        if collapsed && !visible.is_empty() {
            collapsed_members.insert(group, visible);
        }
    }

    fn sidebar_preview_selection(&self) -> Option<Uuid> {
        self.pending_session_activation
            .map(|pending| pending.session_id)
            .or(self.state.selected_session)
    }

    fn keep_sidebar_preview_task(&self, id: Uuid, selected: Option<Uuid>) -> bool {
        selected == Some(id) || self.state.unseen_completions.contains_key(&id)
    }

    fn sidebar_older_tasks_folded(&self, group: SidebarGroup) -> bool {
        !self.sidebar_collapsed_groups.contains(&group)
            && !self.sidebar_older_tasks.expanded.contains(&group)
    }

    pub(super) fn next_sidebar_older_tasks_boundary(&self, now: u64) -> Option<u64> {
        let pinned_folded = self.sidebar_older_tasks_folded(SidebarGroup::Pinned);
        let dormant_folded = self.state.sidebar_grouping == SidebarGrouping::Date
            && self.sidebar_older_tasks_folded(SidebarGroup::Dormant);
        let group_landed = self.state.sidebar_show_landed;
        let landed_folded = group_landed && self.sidebar_older_tasks_folded(SidebarGroup::Landed);
        if !pinned_folded && !dormant_folded && !landed_folded {
            return None;
        }
        let threshold = dormant_threshold_secs(self.state.dormant_after_days);
        self.state
            .sessions
            .iter()
            .filter(|session| {
                session.has_started() && session.archived_at.is_none() && !session.is_busy()
            })
            .filter_map(|session| {
                let (folded, boundary) = if session.pinned_at.is_some() {
                    (
                        pinned_folded,
                        sidebar_older_task_boundary(session, self.state.sidebar_ordering),
                    )
                } else if group_landed
                    && !self.session_is_rushed(session.id)
                    && let Some(recency) = sidebar_landed_recency(session)
                {
                    (landed_folded, sidebar_landed_older_task_boundary(recency))
                } else {
                    (
                        dormant_folded && session_dormant(session, now, threshold),
                        sidebar_older_task_boundary(session, self.state.sidebar_ordering),
                    )
                };
                (folded && boundary > now).then_some(boundary)
            })
            .min()
    }

    pub(super) fn sidebar_older_tasks_mouse_activity(&self) -> Option<impl IntoElement> {
        let last_input = self.sidebar_older_tasks.last_input.clone()?;
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    fn record<Event: gpui::MouseEvent>(
                        window: &mut Window,
                        last_input: &Rc<Cell<Instant>>,
                    ) {
                        let last_input = last_input.clone();
                        window.on_mouse_event(move |_: &Event, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                last_input.set(cx.background_executor().now());
                            }
                        });
                    }
                    record::<MouseDownEvent>(window, &last_input);
                    record::<MouseMoveEvent>(window, &last_input);
                    record::<ScrollEvent>(window, &last_input);
                },
            )
            .absolute()
            .size_full(),
        )
    }

    fn expand_sidebar_older_tasks(&mut self, group: SidebarGroup, cx: &mut Context<Self>) {
        if !self.sidebar_older_tasks.expanded.insert(group) {
            return;
        }
        self.sidebar_rows_fingerprint.set(None);
        cx.notify();

        let now = cx.background_executor().now();
        if let Some(last_input) = &self.sidebar_older_tasks.last_input {
            last_input.set(now);
            return;
        }
        let last_input = Rc::new(Cell::new(now));
        self.sidebar_older_tasks.last_input = Some(last_input.clone());
        let keyboard_clock = last_input.clone();
        let keystrokes = cx.intercept_keystrokes(move |_, _, cx| {
            keyboard_clock.set(cx.background_executor().now());
        });
        self.sidebar_older_tasks.idle_task = Some(cx.spawn(async move |this, cx| {
            let _keystrokes = keystrokes;
            let executor = cx.background_executor();
            loop {
                let elapsed = executor.now().saturating_duration_since(last_input.get());
                let remaining = SIDEBAR_OLDER_TASKS_IDLE_TIMEOUT.saturating_sub(elapsed);
                if remaining.is_zero() {
                    break;
                }
                executor.timer(remaining).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.sidebar_older_tasks = SidebarOlderTasks::default();
                this.sidebar_rows_fingerprint.set(None);
                cx.notify();
            });
        }));
    }

    #[track_caller]
    fn render_sidebar_show_older_tasks(
        &self,
        group: SidebarGroup,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = if count == 1 {
            tr!("sidebar.show_one_older_task")
        } else {
            tr!("sidebar.show_older_tasks", count = count)
        };
        let theme = Theme::current(cx);
        let content = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                icon("icons/eye.svg", 12.0, theme.text_tertiary)
                    .group_hover("sidebar-fold-button", |style| style.text_color(theme.text)),
            )
            .child(label);
        self.render_sidebar_fold_button(
            group,
            content,
            SIDEBAR_ROW_PADDING,
            cx,
            move |this, window, cx| {
                this.expand_sidebar_older_tasks(group, cx);
                if let Some(focus) = this.sidebar_group_header_focuses.borrow().get(&(group, 0)) {
                    window.focus(focus, cx);
                }
            },
        )
    }

    #[track_caller]
    fn render_sidebar_show_more(
        &self,
        group: SidebarGroup,
        dormant: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = if dormant {
            tr!("sidebar.show_dormant")
        } else {
            tr!("sidebar.show_more")
        };
        self.render_sidebar_fold_button(
            group,
            label,
            SIDEBAR_GROUP_CHILD_PADDING,
            cx,
            move |this, _, cx| this.show_more_project_sessions(group, dormant, cx),
        )
    }

    #[track_caller]
    fn render_sidebar_fold_button(
        &self,
        group: SidebarGroup,
        content: impl IntoElement,
        left_padding: f32,
        cx: &mut Context<Self>,
        activate: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let theme = Theme::current(cx);
        let group_key = group.element_key();
        let focus = self
            .sidebar_show_more_focuses
            .borrow_mut()
            .entry(group)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let button = div()
            .id(SharedString::from(format!("sidebar-show-more-{group_key}")))
            .group("sidebar-fold-button")
            .track_focus(&focus)
            .tab_index(0)
            .tab_stop(true)
            .flex_none()
            .cursor_default()
            .text_size(sp(12.5))
            .text_color(theme.text_tertiary)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|style| style.text_color(theme.text))
            .child(content)
            .on_activation(cx, activate);

        div()
            .w_full()
            .h(px(SIDEBAR_SHOW_MORE_ROW_HEIGHT))
            .pl(px(left_padding))
            .flex()
            .items_center()
            .child(button)
    }

    fn show_more_project_sessions(
        &mut self,
        group: SidebarGroup,
        dormant: bool,
        cx: &mut Context<Self>,
    ) {
        // Separate counters keep a click honest: "Show more" reveals live
        // sessions only, "Show dormant" dormant ones only — a reveal never
        // crosses the boundary mid-click.
        let counts = if dormant {
            &mut self.sidebar_project_dormant_reveals
        } else {
            &mut self.sidebar_project_reveal_counts
        };
        let revealed = counts.entry(group).or_default();
        *revealed = revealed.saturating_add(SIDEBAR_PROJECT_REVEAL_BATCH);
        self.sidebar_rows_fingerprint.set(None);
        cx.notify();
    }

    fn toggle_sidebar_group(
        &mut self,
        group: SidebarGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opening the Terminals group selects its last-shown terminal. Folding
        // it only hides the rows and leaves the current page active.
        if group == SidebarGroup::Terminals {
            if self.sidebar_collapsed_groups.contains(&group) {
                self.expand_terminals_group(window, cx);
            } else {
                self.collapse_terminals_group(cx);
            }
            return;
        }
        let collapsed = !self.sidebar_group_collapsed(group);
        self.set_sidebar_group_collapsed(group, collapsed, cx);
    }

    fn sidebar_group_collapsed(&self, group: SidebarGroup) -> bool {
        self.sidebar_employee_folds
            .borrow()
            .is_collapsed(group, &self.sidebar_collapsed_groups)
    }

    pub(super) fn collapse_all_sidebar_groups(&mut self, cx: &mut Context<Self>) {
        let groups = self
            .sidebar_rows_cached()
            .iter()
            .filter_map(|row| match row {
                SidebarRow::Header(group) => Some(*group),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut changed = false;
        for group in groups {
            changed |= self.sidebar_collapsed_groups.insert(group);
            changed |= self.sidebar_older_tasks.reset(group);
            changed |= self.sidebar_project_reveal_counts.remove(&group).is_some();
            changed |= self
                .sidebar_project_dormant_reveals
                .remove(&group)
                .is_some();
        }
        self.terminals_group_held_open = false;
        if changed {
            self.sidebar_rows_fingerprint.set(None);
            cx.notify();
        }
    }

    pub(super) fn set_sidebar_group_collapsed(
        &mut self,
        group: SidebarGroup,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        let auto_expanded = !collapsed
            && self
                .sidebar_employee_folds
                .borrow_mut()
                .collapsed
                .remove(&group);
        let collapse_changed = if collapsed {
            self.sidebar_collapsed_groups.insert(group)
        } else {
            self.sidebar_collapsed_groups.remove(&group)
        };
        // Any fold of the Terminals group releases the hold a deliberate
        // open set — the user has put it away.
        if collapsed && group == SidebarGroup::Terminals {
            self.terminals_group_held_open = false;
        }
        let reveal_reset = collapsed
            && (self.sidebar_project_reveal_counts.remove(&group).is_some()
                | self
                    .sidebar_project_dormant_reveals
                    .remove(&group)
                    .is_some());
        let older_tasks_reset = collapsed && self.sidebar_older_tasks.reset(group);
        if collapse_changed || auto_expanded || reveal_reset || older_tasks_reset {
            self.sidebar_rows_fingerprint.set(None);
            cx.notify();
        }
    }

    fn set_sidebar_grouping(&mut self, grouping: SidebarGrouping, cx: &mut Context<Self>) {
        self.hold_sidebar_peek();
        if self.state.sidebar_grouping == grouping {
            return;
        }
        self.state.sidebar_grouping = grouping;
        self.sidebar_rows_fingerprint.set(None);
        self.sidebar_branch_scan_fingerprint.set(None);
        self.sidebar_branch_scan_generation
            .set(self.sidebar_branch_scan_generation.get().wrapping_add(1));
        self.sidebar_list_state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: Pixels::ZERO,
        });
        self.save();
        cx.notify();
    }

    fn set_sidebar_project_ordering(
        &mut self,
        ordering: SidebarProjectOrdering,
        cx: &mut Context<Self>,
    ) {
        self.hold_sidebar_peek();
        if self.state.sidebar_project_ordering == ordering {
            return;
        }
        if ordering == SidebarProjectOrdering::Manual && self.state.sidebar_project_order.is_empty()
        {
            self.state.sidebar_project_order = self
                .sidebar_rows_cached()
                .iter()
                .filter_map(|row| match row {
                    SidebarRow::Header(group) => sidebar_project_order_entry(*group),
                    _ => None,
                })
                .collect();
        }
        self.state.sidebar_project_ordering = ordering;
        self.sidebar_rows_fingerprint.set(None);
        self.sidebar_list_state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: Pixels::ZERO,
        });
        self.save();
        cx.notify();
    }

    fn move_sidebar_project_group(
        &mut self,
        moving: SidebarProjectOrderEntry,
        target: SidebarProjectOrderEntry,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        if moving == target
            || self.state.sidebar_grouping != SidebarGrouping::Project
            || self.state.sidebar_project_ordering != SidebarProjectOrdering::Manual
        {
            return;
        }
        let is_starred =
            |entry| sidebar_project_order_entry_is_starred(entry, &self.state.projects);
        if is_starred(moving) != is_starred(target) {
            return;
        }

        let mut order = self.state.sidebar_project_order.clone();
        if !order.contains(&target) {
            order.push(target);
        }
        order.retain(|project_id| *project_id != moving);
        let target_index = order
            .iter()
            .position(|project_id| *project_id == target)
            .unwrap_or(order.len());
        order.insert(target_index + usize::from(after), moving);
        if order == self.state.sidebar_project_order {
            return;
        }
        self.state.sidebar_project_order = order;
        self.sidebar_rows_fingerprint.set(None);
        self.save();
        cx.notify();
    }

    fn move_sidebar_project_group_by_keyboard(
        &mut self,
        entry: SidebarProjectOrderEntry,
        direction: isize,
        cx: &mut Context<Self>,
    ) {
        let rows = self.sidebar_rows_cached();
        let entries = rows
            .iter()
            .filter_map(|row| match row {
                SidebarRow::Header(group) => sidebar_project_order_entry(*group),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(index) = entries.iter().position(|candidate| *candidate == entry) else {
            return;
        };
        let moving_is_starred = sidebar_project_order_entry_is_starred(entry, &self.state.projects);
        let target = if direction < 0 {
            entries[..index].iter().rev().find(|candidate| {
                sidebar_project_order_entry_is_starred(**candidate, &self.state.projects)
                    == moving_is_starred
            })
        } else {
            entries[index + 1..].iter().find(|candidate| {
                sidebar_project_order_entry_is_starred(**candidate, &self.state.projects)
                    == moving_is_starred
            })
        };
        if let Some(target) = target {
            self.move_sidebar_project_group(entry, *target, direction > 0, cx);
        }
    }

    fn set_sidebar_ordering(&mut self, ordering: SidebarOrdering, cx: &mut Context<Self>) {
        self.hold_sidebar_peek();
        if self.state.sidebar_ordering == ordering {
            return;
        }
        self.state.sidebar_ordering = ordering;
        self.sidebar_rows_fingerprint.set(None);
        self.sidebar_list_state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: Pixels::ZERO,
        });
        self.save();
        cx.notify();
    }

    pub(super) fn begin_session_rename(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A managed session's editable name is its Boss identity's, not the
        // session title the daemon derived from it.
        let Some(title) = self
            .managed_session_meta(session_id)
            .map(|(_, identity, _)| identity.name)
            .or_else(|| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(localized_session_title)
            })
        else {
            return;
        };

        self.terminal_rename = None;
        self.session_rename = Some(session_id);
        self.session_rename_input.update(cx, |input, cx| {
            input.set_content(title, cx);
            input.select_all_text(cx);
        });
        let focus = self.session_rename_input.read(cx).focus();
        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        cx.notify();
    }

    pub(super) fn commit_session_rename(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.session_rename.take() else {
            return;
        };
        let title = self
            .session_rename_input
            .read(cx)
            .content()
            .trim()
            .to_owned();
        if title.is_empty() {
            cx.notify();
            return;
        }
        // Managed names live in the daemon's Boss document; the operation
        // retitles the session there as well.
        if self.state.boss_experiment_enabled && self.boss_ui.managed.contains(&session_id) {
            self.rename_managed_session(session_id, title, cx);
            cx.notify();
            return;
        }
        let should_update = !title.is_empty()
            && self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .is_some_and(|session| session.title != title);
        if should_update
            && self
                .state
                .session_mut(session_id)
                .is_some_and(|session| session.set_title_from_user(&title))
        {
            self.record_task_metadata(
                session_id,
                waku_protocol::task_metadata::TaskMetadataField::Title,
            );
            self.save();
        }
        cx.notify();
    }

    pub(super) fn cancel_session_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_rename.take().is_none() {
            return;
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn render_sidebar_session_item(
        &self,
        session_id: Uuid,
        shortcut_index: Option<usize>,
        group_alt: bool,
        reveal_on_activation: bool,
        (connects_above, connects_below): (bool, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return div().into_any_element();
        };
        let selected = sidebar_session_selected(
            self.state.selected_session,
            self.pending_session_activation
                .map(|pending| pending.session_id),
            session_id,
        );
        let multi_selected = self
            .sidebar_multi_selection
            .contains(&SidebarSelection::Session(session_id));
        let pinned = session.pinned_at.is_some();
        // Rushed and pinned rows mix projects, so they keep the flat layout and
        // project-name detail even while Project grouping is active. A
        // dormant row sits inside its project there and indents like any
        // sibling; only Date grouping gives it the flat standalone group.
        let grouped_by_project = self.state.sidebar_grouping == SidebarGrouping::Project
            && !pinned
            && !self.session_is_rushed(session_id);
        let left_padding = if grouped_by_project {
            SIDEBAR_GROUP_CHILD_PADDING
        } else {
            SIDEBAR_ROW_PADDING
        };
        let renaming = self.session_rename == Some(session_id);
        let waku = cx.entity().downgrade();
        let menu = self.menu_handle(format!("session-{session_id}"), cx);
        let row_focus = menu.trigger_focus_handle().clone();
        let keyboard_menu = menu.clone();
        let row = task_row_frame(
            SharedString::from(format!("session-{}", session.id)),
            self.sidebar_session_height(session_id),
        );
        let row = row
            .debug_selector(|| format!("session-row-{}", session.id))
            // GPUI also reports hover after layout moves a row under a
            // stationary pointer, so the actions can take space on the next frame.
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.sidebar_hovered_session = Some(session_id);
                } else if this.sidebar_hovered_session == Some(session_id) {
                    this.sidebar_hovered_session = None;
                }
                this.set_transcript_preload_hover(session_id, *hovered, cx);
                cx.notify();
            }))
            .pl(px(left_padding))
            .sidebar_selection(&theme, selected, multi_selected)
            .child(self.render_session_row_body(
                session_id,
                SessionRowSurface::Sidebar {
                    grouped_by_project,
                    group_alt,
                    hovered: self.sidebar_hovered_session == Some(session_id),
                },
                cx,
            ))
            .when(!renaming, |element| {
                let drag_title = SharedString::from(localized_session_title(session));
                element
                    .track_focus(&row_focus)
                    .tab_index(0)
                    // Dragging a row anywhere the composer is reachable
                    // stages a session-reference chip there; dropping it back
                    // on the session it already addresses is a no-op.
                    .on_drag(
                        composer::SidebarSessionDrag {
                            session_id,
                            title: drag_title,
                        },
                        move |drag, _, _, cx| {
                            cx.new(|_| composer::SidebarDragChipView {
                                title: drag.title.clone(),
                                icon: crate::input::ATOM_SESSION_ICON,
                            })
                        },
                    )
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        let key = event.keystroke.key.as_str();
                        if matches!(key, "enter" | "space") {
                            if reveal_on_activation {
                                if event.keystroke.modifiers.modified() {
                                    return;
                                }
                                this.reveal_sticky_sidebar_task(session_id, window, cx);
                            } else {
                                this.select_session(session_id, cx);
                            }
                            cx.stop_propagation();
                        } else if key == "f10" && event.keystroke.modifiers.shift {
                            keyboard_menu.open_context_menu(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let modifiers = event.modifiers();
                        if modifiers.secondary(cx) && modifiers.shift {
                            this.extend_sidebar_multi_selection(
                                SidebarSelection::Session(session_id),
                                cx,
                            );
                        } else if modifiers.secondary(cx) {
                            this.toggle_sidebar_multi_selection(
                                SidebarSelection::Session(session_id),
                                cx,
                            );
                        } else if modifiers.shift {
                            let _ = this.toggle_session_pin(session_id, cx);
                        } else if reveal_on_activation {
                            this.reveal_sticky_sidebar_task(session_id, window, cx);
                            cx.stop_propagation();
                        } else {
                            this.select_session(session_id, cx);
                        }
                    }))
            });
        let row = if renaming {
            div()
                .w_full()
                .child(row)
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    if this.session_rename == Some(session_id) {
                        this.commit_session_rename(cx);
                    }
                }))
                .into_any_element()
        } else {
            context_menu(
                div().w_full().child(row),
                SharedString::from(format!("session-menu-{session_id}")),
                &menu,
                move |cx| {
                    let rename_waku = waku.clone();
                    let rush_waku = waku.clone();
                    let rush_enabled = waku
                        .read_with(cx, |waku, _| waku.session_is_rushed(session_id))
                        .unwrap_or(false);
                    let pin_waku = waku.clone();
                    let unread_waku = waku.clone();
                    let copy_waku = waku.clone();
                    let move_waku = waku.clone();
                    let reclaim_waku = waku.clone();
                    let archive_waku = waku.clone();
                    let remove_waku = waku.clone();
                    // The batch settles at open: a menu on a member of the
                    // multi-selection acts on the whole set, while a menu on
                    // an outsider drops the set and acts on that row alone.
                    let (
                        targets,
                        local_workspace,
                        any_movable,
                        all_pinned,
                        dormant_targets,
                        any_reclaimable,
                    ) = waku
                        .update(cx, |waku, cx| {
                            let targets = if waku
                                .sidebar_multi_selection
                                .contains(&SidebarSelection::Session(session_id))
                            {
                                waku.sidebar_multi_selection_targets()
                            } else {
                                waku.clear_sidebar_multi_selection(cx);
                                vec![session_id]
                            };
                            let session = |target: &Uuid| {
                                waku.state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == *target)
                            };
                            let local_workspace = targets.iter().any(|target| {
                                session(target).is_some_and(|session| session.workspace.is_local())
                            });
                            let any_movable = targets
                                .iter()
                                .any(|target| waku.can_move_session_to_worktree(*target));
                            let all_pinned = targets.iter().all(|target| {
                                session(target).is_some_and(|session| session.pinned_at.is_some())
                            });
                            let dormant_targets = targets
                                .iter()
                                .copied()
                                .filter(|target| {
                                    session(target)
                                        .is_some_and(|session| waku.session_dormant_now(session))
                                })
                                .collect::<Vec<_>>();
                            let any_reclaimable = targets.iter().any(|target| {
                                session(target)
                                    .is_some_and(|session| waku.session_reclaimable(session))
                            });
                            (
                                targets,
                                local_workspace,
                                any_movable,
                                all_pinned,
                                dormant_targets,
                                any_reclaimable,
                            )
                        })
                        .unwrap_or((vec![session_id], false, false, pinned, Vec::new(), false));
                    let all_dormant = dormant_targets.len() == targets.len();
                    // A batch labels every item with the count it acts on —
                    // the multi-selection can hold members the row menu
                    // doesn't show (the active session, folded groups), so
                    // the number is the honest contract.
                    let batch = targets.len() > 1;
                    let item_label = |single: &'static str, many: &'static str, count: usize| {
                        if batch {
                            tr!(many, count = count)
                        } else {
                            tr!(single).to_string()
                        }
                    };
                    let sweep_count = targets.len() - dormant_targets.len();
                    let pin_targets = targets.clone();
                    let unread_targets = targets.clone();
                    let copy_targets = targets.clone();
                    let move_targets = targets.clone();
                    let archive_targets = targets.clone();
                    let sweep_targets = targets.clone();
                    let restore_targets = dormant_targets;
                    let remove_targets = targets;
                    let mut items = vec![
                        // Rename stays single-target: the inline field it
                        // opens can only hold one title.
                        MenuItem::new(tr!("common.rename"), move |window, cx| {
                            let _ = rename_waku.update(cx, |waku, cx| {
                                waku.begin_session_rename(session_id, window, cx);
                            });
                        })
                        .icon("icons/pencil.svg"),
                        MenuItem::new(tr!("rush.toggle"), move |_, cx| {
                            let _ = rush_waku.update(cx, |waku, cx| {
                                waku.hold_sidebar_peek();
                                waku.toggle_rush(session_id, cx);
                            });
                        })
                        .icon("icons/zap.svg")
                        .selected(rush_enabled),
                        MenuItem::new(
                            if all_pinned {
                                item_label("session.unpin", "session.unpin_many", pin_targets.len())
                            } else {
                                item_label("session.pin", "session.pin_many", pin_targets.len())
                            },
                            move |_, cx| {
                                let _ = pin_waku.update(cx, |waku, cx| {
                                    waku.set_sessions_pinned(&pin_targets, !all_pinned, cx);
                                });
                            },
                        )
                        .shortcut_action(&ToggleSessionPin)
                        .icon(if all_pinned {
                            "icons/pin-off.svg"
                        } else {
                            "icons/pin.svg"
                        }),
                        MenuItem::new(
                            item_label(
                                "session.mark_unread",
                                "session.mark_unread_many",
                                unread_targets.len(),
                            ),
                            move |_, cx| {
                                let _ = unread_waku.update(cx, |waku, cx| {
                                    waku.hold_sidebar_peek();
                                    for target in &unread_targets {
                                        waku.mark_session_unread(*target, cx);
                                    }
                                });
                            },
                        )
                        .shortcut_action(&MarkSessionUnread)
                        .icon("icons/eye-off.svg"),
                        MenuItem::new(
                            item_label(
                                "session.copy_working_directory",
                                "session.copy_working_directory_many",
                                copy_targets.len(),
                            ),
                            move |_, cx| {
                                let _ = copy_waku.update(cx, |waku, cx| {
                                    waku.hold_sidebar_peek();
                                    waku.copy_sessions_working_directory(&copy_targets, cx);
                                });
                            },
                        )
                        .shortcut_action(&CopyWorkingDirectory)
                        .icon("icons/copy.svg"),
                    ];
                    if local_workspace {
                        items.push(
                            MenuItem::new(
                                item_label(
                                    "session.move_to_worktree",
                                    "session.move_to_worktree_many",
                                    move_targets.len(),
                                ),
                                move |_, cx| {
                                    let _ = move_waku.update(cx, |waku, cx| {
                                        waku.hold_sidebar_peek();
                                        for target in &move_targets {
                                            waku.move_session_to_worktree(*target, None, cx);
                                        }
                                    });
                                },
                            )
                            .icon("icons/fork.svg")
                            .disabled(!any_movable),
                        );
                    }
                    // Sweep and restore are complementary halves of the same
                    // lifecycle: a mixed multi-selection can show both, each
                    // acting on the half it applies to.
                    if !all_dormant {
                        let sweep_waku = waku.clone();
                        items.push(
                            MenuItem::new(
                                item_label("session.sweep", "session.sweep_many", sweep_count),
                                move |window, cx| {
                                    let _ = sweep_waku.update(cx, |waku, cx| {
                                        for target in &sweep_targets {
                                            waku.sweep_session(*target, window, cx);
                                        }
                                    });
                                },
                            )
                            .icon("icons/broom.svg"),
                        );
                    }
                    if !restore_targets.is_empty() {
                        let restore_waku = waku.clone();
                        items.push(
                            MenuItem::new(
                                item_label(
                                    "session.restore",
                                    "session.restore_many",
                                    restore_targets.len(),
                                ),
                                move |_, cx| {
                                    let _ = restore_waku.update(cx, |waku, cx| {
                                        waku.restore_dormant_sessions(&restore_targets, cx);
                                    });
                                },
                            )
                            .icon("icons/rotate-cw.svg"),
                        );
                    }
                    // The dialog lists every eligible session — the menu
                    // entry is a discovery surface, not a per-row action.
                    if any_reclaimable {
                        items.push(
                            MenuItem::new(tr!("session.reclaim_space"), move |window, cx| {
                                let _ = reclaim_waku.update(cx, |waku, cx| {
                                    waku.hold_sidebar_peek();
                                    waku.open_reclaim_dialog(window, cx);
                                });
                            })
                            .icon("icons/container.svg"),
                        );
                    }
                    items.extend([
                        MenuItem::new(
                            item_label(
                                "session.archive",
                                "session.archive_many",
                                archive_targets.len(),
                            ),
                            move |window, cx| {
                                let _ = archive_waku.update(cx, |waku, cx| {
                                    waku.hold_sidebar_peek();
                                    let deliverables =
                                        waku.sidebar_deliverable_multi_selection_targets();
                                    waku.archive_sidebar_targets(
                                        archive_targets.clone(),
                                        deliverables,
                                        window,
                                        cx,
                                    );
                                });
                            },
                        )
                        .shortcut_action(&ArchiveSession)
                        .icon("icons/archive.svg"),
                        MenuItem::Separator,
                        MenuItem::new(
                            item_label(
                                "common.remove",
                                "session.remove_many",
                                remove_targets.len(),
                            ),
                            move |window, cx| {
                                let _ = remove_waku.update(cx, |waku, cx| {
                                    waku.hold_sidebar_peek();
                                    for target in &remove_targets {
                                        waku.remove_session(*target, window, cx)
                                    }
                                });
                            },
                        )
                        .icon("icons/trash.svg"),
                    ]);
                    items
                },
            )
        };

        task_list_item(row)
            // Keep the outline visible over selection and bridge only gaps within the group.
            .when(connects_above || connects_below, |element| {
                let color = theme.text.opacity(0.16);
                let gap = px(SIDEBAR_SESSION_ROW_GAP);
                let outline = div()
                    .debug_selector(|| format!("sidebar-related-task-outline-{session_id}"))
                    .absolute()
                    .inset_0()
                    .when(!connects_below, |edge| edge.bottom(gap));
                if !multi_selected && connects_above != connects_below {
                    return element.child(outline.child(crate::ui::style::sidebar_group_end(
                        !connects_above,
                        gap,
                        color,
                    )));
                }
                element.child(
                    outline
                        .border_l_1()
                        .border_r_1()
                        .border_color(color)
                        .when(!connects_above, |edge| edge.border_t_1().rounded_t(px(9.0)))
                        .when(!connects_below, |edge| edge.border_b_1().rounded_b(px(9.0))),
                )
            })
            .when(
                selected
                    && self
                        .sidebar_jump_flash
                        .is_some_and(|(id, _)| id == session_id),
                |element| {
                    let generation = self.sidebar_jump_flash.unwrap().1;
                    let wash = div()
                        .absolute()
                        .top_0()
                        .bottom(px(SIDEBAR_SESSION_ROW_GAP))
                        .left_0()
                        .right_0()
                        .rounded(px(if multi_selected { 9. } else { 12. }))
                        .bg(theme.accent.opacity(0.24));
                    element.child(if cx.reduce_motion() {
                        wash.into_any_element()
                    } else {
                        wash.with_animation(
                            SharedString::from(format!("sidebar-jump-flash-{generation}")),
                            Animation::new(Duration::from_millis(450)),
                            |wash, delta| wash.opacity(1.0 - delta),
                        )
                        .into_any_element()
                    })
                },
            )
            .when_some(shortcut_index, |element, index| {
                // `theme.sidebar` stays clear while vibrancy draws the real
                // surface, so the fade borrows the solid tint at reduced alpha
                // rather than covering the blur with an opaque patch.
                let fade = if selected && !multi_selected {
                    theme.navigation_selection
                } else if theme.sidebar.a == 0.0 {
                    theme.sidebar_drag_background.opacity(0.85)
                } else {
                    theme.sidebar
                };
                element.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom(px(SIDEBAR_SESSION_ROW_GAP))
                        .right_0()
                        .flex()
                        .child(div().h_full().w(px(SIDEBAR_SHORTCUT_CHIP_FADE_WIDTH)).bg(
                            linear_gradient(
                                90.0,
                                linear_color_stop(fade.opacity(0.0), 0.0),
                                linear_color_stop(fade, 1.0),
                            ),
                        ))
                        .child(
                            div()
                                .h_full()
                                .pr(px(SIDEBAR_ROW_PADDING))
                                .rounded_tr(px(9.0))
                                .rounded_br(px(9.0))
                                .bg(fade)
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .h(px(18.0))
                                        .px(px(5.0))
                                        .rounded(px(4.0))
                                        .border(hairline())
                                        .border_color(theme.border_subtle)
                                        .bg(theme.raised)
                                        .flex()
                                        .items_center()
                                        .text_size(sp(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_secondary)
                                        .child(SharedString::from(sidebar_shortcut_chip_label(
                                            index,
                                        ))),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    /// The Option-held detail a session row shows in place of its project:
    /// the resolved model name plus its reasoning effort when set.
    /// `session_options` resolves packed model suffixes and rejects traits
    /// the selected model does not support, matching the driver options.
    pub(super) fn session_sidebar_model_detail(&self, session: &AgentSession) -> String {
        let options = self.session_options(session);
        let model = self.model_display_name_on(
            self.daemons.session_owner(session.id),
            session.provider,
            options.model.as_deref(),
        );
        let effort = options.reasoning_effort.as_deref().map(|effort| {
            self.reasoning_effort_label_on(
                self.daemons.session_owner(session.id),
                session.provider,
                options.model.as_deref(),
                effort,
            )
        });
        match effort {
            Some(effort) => format!("{model} · {effort}"),
            None => model,
        }
    }

    /// The session row's right-edge status glyph — the classic task
    /// indicators: a spinner while a turn runs, the attention glyphs for
    /// parked states, the unseen-completion dot, and the landed or idle Jev marker.
    /// Session rows, boss rows, and employee rows all draw from this one
    /// mapping so the sidebar reads one status language — employees alone
    /// skip the unseen-completion dot, since a finished turn is their
    /// steady state rather than news to surface.
    pub(super) fn session_status_indicator(
        &self,
        session: &AgentSession,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let session_id = session.id;
        // A task whose remote host is offline wears the unplug marker — its
        // stored turn state is stale while the host cannot answer.
        if let waku_client::DaemonKey::Remote(host) = self.daemons.session_owner(session_id)
            && !self.remote_host_connected(host)
        {
            return Some(
                div()
                    .id(SharedString::from(format!("session-offline-{session_id}")))
                    .flex_none()
                    .size(px(12.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(Tooltip::text(tr!("sidebar.offline")))
                    .child(icon("icons/unplug.svg", 12.0, theme.text_tertiary))
                    .into_any_element(),
            );
        }
        match session.status {
            SessionStatus::Connecting | SessionStatus::Working => Some(motion::spin_slow(icon(
                "icons/loader-circle.svg",
                12.0,
                status_color(theme, session.status),
            ))),
            SessionStatus::Idle if session.last_work_hit_land_conflict() => Some(
                div()
                    .id(SharedString::from(format!(
                        "session-land-conflict-{session_id}"
                    )))
                    .tooltip(Tooltip::text(tr!("sidebar.land_rebase_conflict")))
                    .child(icon("icons/check.svg", 12.0, theme.success))
                    .into_any_element(),
            ),
            SessionStatus::Background => Some(
                icon(
                    "icons/hourglass.svg",
                    12.0,
                    status_color(theme, session.status),
                )
                .into_any_element(),
            ),
            SessionStatus::Waiting => Some(
                icon("icons/alert.svg", 12.0, status_color(theme, session.status))
                    .into_any_element(),
            ),
            SessionStatus::Failed => Some(
                icon(
                    "icons/x-bold.svg",
                    12.0,
                    status_color(theme, session.status),
                )
                .into_any_element(),
            ),
            SessionStatus::Idle
                if !self.session_is_employee(session)
                    && self.state.unseen_completions.contains_key(&session_id) =>
            {
                Some(
                    div()
                        .flex_none()
                        .size(px(12.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(7.0)).rounded_full().bg(theme.info))
                        .into_any_element(),
                )
            }
            SessionStatus::Idle if session.last_work_landed() => Some(
                div()
                    .id(SharedString::from(format!("session-landed-{session_id}")))
                    .tooltip(Tooltip::text(tr!("settings.archived_landed")))
                    .child(icon("icons/check.svg", 12.0, theme.success))
                    .into_any_element(),
            ),
            // An idle, all-seen task can still carry its last turn's
            // Jev verdict: the marker rides the slot as ambient state
            // until the task lands or the next turn is scored.
            SessionStatus::Idle => self.session_sidebar_marker(session).map(|marker| {
                div()
                    .id(SharedString::from(format!("session-marker-{session_id}")))
                    .flex_none()
                    .size(px(12.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(Tooltip::text(tr!(marker.label_key)))
                    .child(icon(marker.icon, 12.0, marker.tone.color(theme)))
                    .into_any_element()
            }),
        }
    }

    /// The trailing sidebar control slot is 20 px wide, matching the
    /// hover-revealed archive button. Status glyphs stay centered in that
    /// same slot so changing status does not move their horizontal position.
    pub(super) fn sidebar_status_slot(indicator: AnyElement) -> Div {
        div()
            .flex_none()
            .w(px(20.0))
            .h(sp(TextRole::RowTitle.metrics().1))
            .flex()
            .items_center()
            .justify_center()
            .child(indicator)
    }

    fn session_row_controls(
        &self,
        session: &AgentSession,
        group_name: &SharedString,
        group_alt: bool,
        sidebar_hovered: Option<bool>,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let session_id = session.id;
        let pinned = session.pinned_at.is_some();
        let dormant = self.session_dormant_now(session);
        let theme = Theme::current(cx);
        let alt_effective = self.sidebar_alt_held || group_alt;
        let archive_focus = self
            .sidebar_session_archive_focuses
            .borrow_mut()
            .entry(session_id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        // The archive control borrows the status slot: it stays zero-width
        // until the row is hovered or the button takes keyboard focus.
        let archive_button = div()
            .id(SharedString::from(format!("session-archive-{session_id}")))
            .debug_selector(|| format!("session-archive-{session_id}"))
            .track_focus(&archive_focus)
            .tab_index(0)
            .flex_none()
            .w_0()
            .h(sp(TextRole::RowTitle.metrics().1))
            .overflow_hidden()
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .opacity(0.0)
            .when(sidebar_hovered == Some(true), |element| {
                element.w(px(20.0)).opacity(1.0)
            })
            .when(sidebar_hovered.is_none(), |element| {
                element.group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
            })
            .focus_visible(|style| style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight()))
            .hover(|style| style.bg(theme.overlay))
            .tooltip(Tooltip::text_with_action(
                tr!("session.archive"),
                &ArchiveSession,
            ))
            .child(icon("icons/archive.svg", 12.0, theme.text_secondary))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.archive_session(session_id, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.archive_session(session_id, window, cx);
                    cx.stop_propagation();
                }
            }));
        let pin_focus = self
            .sidebar_session_pin_focuses
            .borrow_mut()
            .entry(session_id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        // The pin control shares the archive control's reveal: zero-width
        // until the row is hovered or the button takes keyboard focus.
        // Holding Option retasks the pin control: on an ordinary row it
        // sweeps to Dormant, on a dormant row it restores. The click still
        // reads the event's own modifiers so a press that lands before the
        // modifiers-changed repaint sweeps too.
        let pin_button = div()
            .id(SharedString::from(format!("session-pin-{session_id}")))
            .debug_selector(|| format!("session-pin-{session_id}"))
            .track_focus(&pin_focus)
            .tab_index(0)
            .flex_none()
            .w_0()
            .h(sp(TextRole::RowTitle.metrics().1))
            .overflow_hidden()
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .opacity(0.0)
            .when(sidebar_hovered == Some(true), |element| {
                element.w(px(20.0)).opacity(1.0)
            })
            .when(sidebar_hovered.is_none(), |element| {
                element.group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
            })
            .focus_visible(|style| style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight()))
            .hover(|style| style.bg(theme.overlay))
            .when(!alt_effective, |element| {
                element.tooltip(Tooltip::text_with_action(
                    if pinned {
                        tr!("session.unpin")
                    } else {
                        tr!("session.pin")
                    },
                    &ToggleSessionPin,
                ))
            })
            .when(alt_effective, |element| {
                element.tooltip(Tooltip::text(if dormant {
                    tr!("session.restore")
                } else {
                    tr!("session.sweep")
                }))
            })
            .child(icon(
                if alt_effective {
                    if dormant {
                        "icons/rotate-cw.svg"
                    } else {
                        "icons/broom.svg"
                    }
                } else if pinned {
                    "icons/pin-filled.svg"
                } else {
                    "icons/pin.svg"
                },
                12.0,
                theme.text_secondary,
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if event.modifiers().alt || this.sidebar_alt_held || group_alt {
                    if dormant {
                        this.restore_dormant_sessions(&[session_id], cx);
                    } else {
                        this.sweep_session(session_id, window, cx);
                    }
                } else {
                    let _ = this.toggle_session_pin(session_id, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    let _ = this.toggle_session_pin(session_id, cx);
                    cx.stop_propagation();
                }
            }));
        [
            pin_button.into_any_element(),
            archive_button.into_any_element(),
        ]
    }

    /// Palette rows keep the standard project detail and status visible.
    /// The palette owns all interaction and reserves two lines per task.
    pub(super) fn render_session_row_body(
        &self,
        session_id: Uuid,
        surface: SessionRowSurface,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let interactive = !matches!(surface, SessionRowSurface::Palette);
        let (grouped_by_project, group_alt, sidebar_hovered) = match surface {
            SessionRowSurface::Sidebar {
                grouped_by_project,
                group_alt,
                hovered,
            } => (grouped_by_project, group_alt, Some(hovered)),
            SessionRowSurface::BigPicture => (false, false, None),
            SessionRowSurface::Palette => (false, false, Some(false)),
        };
        let alt_effective = interactive && (self.sidebar_alt_held || group_alt);
        let theme = Theme::current(cx);
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return div().into_any_element();
        };
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id);
        // A friend delivery labels its sender under the title — in any
        // grouping, ahead of the project name or branch the slot would
        // otherwise show.
        let detail_label = if let Some(name) = session.friend_peer_name.as_deref() {
            Some(SharedString::from(name.to_owned()))
        } else if grouped_by_project {
            persisted_sidebar_branch_label(&session.workspace)
                .map(|branch| SharedString::from(branch.to_owned()))
                .or_else(|| {
                    if !matches!(&session.workspace, SessionWorkspace::Local) {
                        return None;
                    }
                    project.and_then(|project| {
                        self.sidebar_branch_labels
                            .borrow()
                            .get(&project.path)
                            .cloned()
                    })
                })
        } else {
            Some(SharedString::from(
                if project.is_some_and(Project::is_projectless) {
                    tr!("project.chat")
                } else {
                    project
                        .map(Project::display_name)
                        .unwrap_or_else(|| tr!("sidebar.unknown_project"))
                },
            ))
        };
        // Date grouping and Big Picture cards have no project header to carry
        // the host name, so the detail line wears it — plus the host's
        // needs-auth state while it is disconnected (plain offline is the
        // row's unplug indicator). Selecting the row is itself the retry
        // path.
        let (detail_label, session_remote) = match self.session_host(session_id) {
            waku_client::DaemonKey::Remote(host) if !grouped_by_project => {
                let host_name = self.remote_host_name(host);
                let state = (!self.remote_host_connected(host)
                    && self.needs_auth_hosts.contains(&host))
                .then(|| tr!("sidebar.needs_auth"));
                let label = match (detail_label, host_name, state) {
                    (Some(label), Some(host), Some(state)) => {
                        format!("{label} · {host} · {state}")
                    }
                    (Some(label), Some(host), None) => format!("{label} · {host}"),
                    (None, Some(host), Some(state)) => format!("{host} · {state}"),
                    (None, Some(host), None) => host,
                    (label, None, _) => label.map(|label| label.to_string()).unwrap_or_default(),
                };
                (Some(SharedString::from(label)), true)
            }
            _ => (detail_label, false),
        };
        let checkout_status = self.sidebar_checkout_status_for(session, cx);
        let detail_icon = if session.friend_peer_id.is_some() {
            "icons/user-round.svg"
        } else if grouped_by_project {
            "icons/git-branch.svg"
        } else if session_remote {
            "icons/server.svg"
        } else if project.is_some_and(Project::is_projectless) {
            "icons/chat.svg"
        } else if project.is_some_and(Project::is_friends) {
            "icons/friends.svg"
        } else if project.is_some_and(|project| project.friend_peer_id.is_some()) {
            "icons/user-round.svg"
        } else {
            "icons/folder.svg"
        };
        let status_indicator = self.session_status_indicator(session, &theme);
        let has_indicator = status_indicator.is_some() || session.incognito;
        // The pinned right-edge cluster holds the 20 px status slot and the
        // 12 px incognito glyph. Reserve room for each so neither overlaps
        // the title when both are present.
        let indicator_margin = if status_indicator.is_some() && session.incognito {
            px(30.0)
        } else if status_indicator.is_some() {
            px(14.0)
        } else {
            px(6.0)
        };
        let rename_input = (interactive && self.session_rename == Some(session_id))
            .then(|| self.session_rename_input.clone());
        let title = if let Some(rename_input) = rename_input {
            div()
                .id(SharedString::from(format!(
                    "session-rename-field-{session_id}"
                )))
                .key_context(SESSION_RENAME_PARENT_CONTEXT)
                .on_action(cx.listener(|this, _: &CancelSessionRename, window, cx| {
                    this.cancel_session_rename(window, cx);
                }))
                .h(sp(TextRole::RowTitle.metrics().1))
                .flex_1()
                .min_w_0()
                .px(px(4.0))
                .rounded(px(4.0))
                .border(hairline())
                .border_color(theme.accent)
                .bg(theme.inset)
                .flex()
                .items_center()
                .ui_text(TextRole::RowTitle)
                .text_color(theme.text)
                .when(has_indicator, |element| element.mr(indicator_margin))
                .child(rename_input)
                .into_any_element()
        } else {
            task_row_title(&theme)
                .id(SharedString::from(format!("session-title-{session_id}")))
                .debug_selector(|| format!("session-title-{session_id}"))
                .when(interactive, |title| {
                    title.on_click(cx.listener(
                        move |this, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() == 2 {
                                this.begin_session_rename(session_id, window, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                })
                .when(has_indicator, |element| element.mr(indicator_margin))
                .child(SharedString::from(localized_session_title(session)))
                .into_any_element()
        };
        // The selected task's composer already shows the text, so the row
        // previews drafts only for sessions that aren't selected.
        let draft_preview = (interactive && self.sidebar_can_preview_draft(session_id))
            .then(|| sidebar_draft_preview(&self.composer_drafts, session))
            .flatten();
        let pull_request_badge = self
            .state
            .github
            .task_pull_requests_enabled
            .then(|| {
                self.sidebar_pull_requests
                    .borrow()
                    .get(&session_id)
                    .and_then(|entries| {
                        sidebar_pull_request_badge(entries, session_pull_request_window(session))
                    })
            })
            .flatten();
        // The informational-blue dot an unread notification thread earns —
        // a status marker, not a control. The header chip owns interaction.
        let pull_request_unread = self.state.github.task_pull_requests_enabled
            && self
                .sidebar_pull_requests
                .borrow()
                .get(&session_id)
                .is_some_and(|entries| {
                    session_pull_requests_in_window(entries, session_pull_request_window(session))
                        .iter()
                        .any(|entry| self.notifications.has_unread_pull_request(&entry.url))
                });
        // Option temporarily trades the project/checkout detail for the
        // model and reasoning effort this session is configured to use.
        // `session_options` resolves packed model suffixes and rejects traits
        // the selected model does not support, matching the driver options.
        let model_detail = alt_effective.then(|| self.session_sidebar_model_detail(session));
        let has_detail_label = detail_label.is_some() || model_detail.is_some();
        let group_name = SharedString::from(format!("session-row-{session_id}"));

        div()
            .when(sidebar_hovered.is_none(), |element| {
                element.group(group_name.clone())
            })
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(NavigationRow::STANDARD.line_gap))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .ui_text(TextRole::RowTitle)
                    .relative()
                    .child(title)
                    .when(interactive, |row| {
                        row.children(self.session_row_controls(
                            session,
                            &group_name,
                            group_alt,
                            sidebar_hovered,
                            cx,
                        ))
                    })
                    .when(has_indicator, |element| {
                        // The indicators are pinned to the row's right edge
                        // rather than participating in the flex flow: the
                        // zero-width pin/archive pair can expand under a
                        // stale hover or focus state and must never push
                        // them off the timestamp edge.
                        element.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(4.0))
                                .when(sidebar_hovered == Some(true), |element| element.invisible())
                                .when(sidebar_hovered.is_none(), |element| {
                                    element
                                        .group_hover(group_name.clone(), |style| style.invisible())
                                })
                                .when(session.incognito, |element| {
                                    element.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "session-incognito-{session_id}"
                                            )))
                                            .flex_none()
                                            .size(px(12.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(Tooltip::text(tr!("session.incognito")))
                                            .child(icon(
                                                "icons/ghost.svg",
                                                12.0,
                                                theme.text_tertiary,
                                            )),
                                    )
                                })
                                .when_some(status_indicator, |element, indicator| {
                                    element.child(Self::sidebar_status_slot(indicator))
                                }),
                        )
                    }),
            )
            .when_some(draft_preview, |element, preview| {
                let draft_color =
                    sidebar_draft_preview_color(&theme, self.state.sidebar_draft_preview_color);
                element.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .ui_text(TextRole::Detail)
                        .text_color(draft_color)
                        .child(icon("icons/pencil.svg", 12.0, draft_color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .debug_selector(|| format!("session-draft-{session_id}"))
                                .child(preview),
                        ),
                )
            })
            .child(
                task_row_detail()
                    .when_some(model_detail, |element, label| {
                        element
                            .child(provider_mark(session.provider, 12.5, theme.text_tertiary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .text_color(theme.text_tertiary)
                                    .child(div().min_w_0().truncate().child(label))
                                    .child(div().flex_1()),
                            )
                    })
                    .when_some(detail_label.filter(|_| !alt_effective), |element, label| {
                        element
                            .child(icon(detail_icon, 12.5, theme.text_tertiary))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .text_color(theme.text_tertiary)
                                    .child(div().min_w_0().truncate().child(label))
                                    .when(
                                        !alt_effective
                                            && checkout_status
                                                .is_some_and(|status| status.uncommitted_changes),
                                        |element| {
                                            element.child(icon(
                                                "icons/asterisk.svg",
                                                12.0,
                                                theme.text_ghost,
                                            ))
                                        },
                                    ),
                            )
                            .when_some(
                                (!alt_effective)
                                    .then_some(checkout_status)
                                    .flatten()
                                    .map(|status| status.unpushed_commits)
                                    .filter(|count| *count > 0),
                                |element, count| {
                                    element.child(
                                        div()
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(icon(
                                                "icons/arrow-up.svg",
                                                12.0,
                                                theme.text_tertiary,
                                            ))
                                            .child(
                                                div()
                                                    .ui_text(TextRole::Detail)
                                                    .text_color(theme.text_tertiary)
                                                    .child(SharedString::from(count.to_string())),
                                            ),
                                    )
                                },
                            )
                            .child(div().flex_1())
                    })
                    .when(!has_detail_label, |element| element.child(div().flex_1()))
                    .when(session.workspace.is_worktree(), |element| {
                        element.child(icon("icons/fork.svg", 11.0, theme.text_tertiary))
                    })
                    .when_some(pull_request_badge, |element, badge| {
                        let color = sidebar_pull_request_color(&theme, badge.state);
                        element.child(
                            div()
                                .id(SharedString::from(format!("session-pr-{session_id}")))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .when(pull_request_unread, |element| {
                                    element.child(div().size(px(5.0)).rounded_full().bg(theme.info))
                                })
                                .child(icon(sidebar_pull_request_icon(badge.state), 12.0, color))
                                .child(div().ui_text(TextRole::Detail).text_color(color).child(
                                    if badge.others == 0 {
                                        format!("#{}", badge.number)
                                    } else {
                                        format!("#{} +{}", badge.number, badge.others)
                                    },
                                ))
                                .when_some(badge.check_status, |element, status| {
                                    element.child(icon(
                                        sidebar_check_status_icon(status),
                                        11.5,
                                        sidebar_check_status_color(&theme, status),
                                    ))
                                })
                                .when_some(badge.review_decision, |element, decision| {
                                    element.child(icon(
                                        sidebar_review_decision_icon(decision),
                                        11.5,
                                        sidebar_review_decision_color(&theme, decision),
                                    ))
                                })
                                .tooltip(Tooltip::text(if pull_request_unread {
                                    format!(
                                        "{} · {}",
                                        sidebar_pull_request_tooltip(&badge),
                                        tr!("notifications.new_activity")
                                    )
                                } else {
                                    sidebar_pull_request_tooltip(&badge)
                                })),
                        )
                    })
                    .when_some(
                        session_time_label(session, unix_time(), alt_effective),
                        |element, label| {
                            element.child(
                                div()
                                    .flex_none()
                                    .debug_selector(|| {
                                        format!(
                                            "session-time-{}-{}",
                                            session.id,
                                            if alt_effective { "date" } else { "age" }
                                        )
                                    })
                                    .ui_text(TextRole::Detail)
                                    .text_color(theme.text_tertiary)
                                    .child(SharedString::from(label)),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    // ── Header ─────────────────────────────────────────────────────────────

    /// Shared window chrome. Page headers supply only their own identity/actions;
    /// navigation and native window controls always have exactly one owner.
    pub(super) fn render_header_frame(
        &self,
        content: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let left_window_controls = (!self.sidebar_visible)
            .then(|| {
                self.render_client_window_controls(
                    super::window_chrome::WindowControlSide::Left,
                    window,
                    cx,
                )
            })
            .flatten();
        let right_window_controls = (!self.right_panel_slot_visible())
            .then(|| {
                self.render_client_window_controls(
                    super::window_chrome::WindowControlSide::Right,
                    window,
                    cx,
                )
            })
            .flatten();
        div()
            .id("window-header")
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(if self.sidebar_visible {
                px(8.0)
            } else {
                px(2.0)
            })
            .children(left_window_controls)
            // The header starts where the sidebar ends, so until the sidebar
            // is wide enough to host the traffic lights itself the header has
            // to clear them. Steady state with the sidebar open adds nothing;
            // a sidebar sliding in shrinks the inset as it takes the lights
            // over, which is what keeps the title from passing under them.
            .pl(if self.sidebar_visible {
                px(14.0 + (TRAFFIC_LIGHT_CLEARANCE - self.sidebar_rendered_width).max(0.0))
            } else {
                px(8.0)
            })
            .pr(px(14.0))
            .when(!self.sidebar_visible, |element| {
                element
                    // The drag region and icon cluster are one leading unit:
                    // the header's own 2px gap must not slip between them, or
                    // the icons land right of the sidebar titlebar's and jump
                    // when the hover-peek rail slides in.
                    .child(
                        div()
                            .h_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(
                                self.window_drag_region(
                                    div()
                                        .id("header-traffic-light-drag-region")
                                        .w(px(TRAFFIC_LIGHT_CLEARANCE - 8.0))
                                        .h_full()
                                        .flex_none(),
                                    cx,
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(self.render_sidebar_toggle(cx))
                                    .child(self.render_unseen_completion_bell(cx))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(self.render_history_button(
                                                "navigate-back",
                                                "icons/arrow-left.svg",
                                                !self.session_navigation.back.is_empty(),
                                                true,
                                                cx,
                                            ))
                                            .child(self.render_history_button(
                                                "navigate-forward",
                                                "icons/arrow-right.svg",
                                                !self.session_navigation.forward.is_empty(),
                                                false,
                                                cx,
                                            )),
                                    ),
                            ),
                    )
            })
            .child(div().flex_1().min_w_0().h_full().child(content))
            .children(right_window_controls)
    }

    pub(super) fn render_header(
        &self,
        screen: super::render::MainScreen,
        deliverable_header: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let content = self.render_task_header_content(screen, deliverable_header, None, window, cx);
        self.render_header_frame(content, window, cx)
    }

    pub(super) fn render_rush_task_header(
        &self,
        session_id: Uuid,
        controls: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(14.0))
            .child(self.render_task_header_content(
                super::render::MainScreen::Session,
                None,
                Some((session_id, controls)),
                window,
                cx,
            ))
    }

    fn render_task_header_content(
        &self,
        screen: super::render::MainScreen,
        deliverable_header: Option<AnyElement>,
        rush: Option<(Uuid, AnyElement)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        use super::render::MainScreen;
        let deliverable_page = deliverable_header.is_some();
        let session_surface = !deliverable_page
            && matches!(screen, MainScreen::Session | MainScreen::VoiceScratchpad);
        let session = if let Some((id, _)) = &rush {
            self.state.sessions.iter().find(|session| session.id == *id)
        } else {
            session_surface.then(|| self.selected_session()).flatten()
        };
        if rush.is_none() {
            self.ensure_sidebar_pull_requests(cx);
        }
        let title = match screen {
            MainScreen::Terminal(terminal_id) => self
                .terminal_records
                .get(&terminal_id)
                .and_then(|record| record.custom_title.clone())
                .or_else(|| {
                    self.right_panel_terminals
                        .get(&terminal_id)
                        .map(|terminal| single_line_label(terminal.read(cx).title()))
                        .filter(|title| !title.is_empty())
                })
                .unwrap_or_else(|| tr!("right_panel.terminal")),
            MainScreen::Session | MainScreen::VoiceScratchpad => session
                .map(|session| {
                    if session.display_title() == AgentSession::DEFAULT_TITLE && session.incognito {
                        tr!("session.new_incognito_task")
                    } else {
                        localized_session_title(session)
                    }
                })
                .unwrap_or_else(|| tr!("session.new_task")),
            // These screens supply their own header content through render_header_frame.
            MainScreen::GitCommitOverview
            | MainScreen::Brain
            | MainScreen::Automations
            | MainScreen::Projects
            | MainScreen::Inbox
            | MainScreen::Deliverable => String::new(),
        };
        let employee_job_title = session.and_then(|session| {
            self.boss_ui
                .job_titles
                .get(&session.id)
                .filter(|title| !title.is_empty())
        });
        let agent_preset_label = (!deliverable_page)
            .then(|| {
                session
                    .filter(|session| {
                        session.provider == ProviderKind::DeepSeek && session.has_started()
                    })
                    .and_then(|session| self.agent_preset_label_for_session(session))
            })
            .flatten();
        // A managed session's header leads with its Boss identity —
        // avatar, name, and job title — in place of the session title the
        // daemon keeps in sync with it.
        let managed_identity = session_surface
            .then(|| {
                session.and_then(|session| {
                    self.managed_session_meta(session.id)
                        .map(|(_, identity, job_title)| (session.id, identity, job_title))
                })
            })
            .flatten();
        let environment = if session_surface && self.state.sandbox_experiment_enabled {
            session.map(AgentSession::environment)
        } else {
            None
        }
        .unwrap_or_default();
        // The chip reads durable state — `archived_at` plus the
        // `boss_managed` stamp — so it still answers after the employee's
        // roster record retires.
        let archived_chip = session_surface
            && session.is_some_and(|session| self.session_is_archived_employee(session));
        let header = div()
            .w_full()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(7.0));
        let title = div()
            .id("header-title-drag-region")
            .h_full()
            .min_w_0()
            .flex_shrink(1.0)
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(match (deliverable_header, &managed_identity) {
                (Some(header), _) => header,
                (None, Some((session_id, identity, job_title))) => {
                    self.render_managed_session_identity(*session_id, identity, job_title, cx)
                }
                (None, None) => div()
                    .min_w_0()
                    .truncate()
                    .ui_text(TextRole::Header)
                    .text_color(theme.text)
                    .child(SharedString::from(title.clone()))
                    .into_any_element(),
            })
            .when(archived_chip, |element| {
                element.child(
                    div()
                        .id("session-archived-badge")
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(8.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .bg(theme.overlay)
                        .text_size(sp(12.5))
                        .text_color(theme.text_secondary)
                        .child(icon("icons/archive.svg", 11.0, theme.text_tertiary))
                        .child(tr_cow!("session.archived_chip")),
                )
            })
            .children(
                (managed_identity.is_none() && !deliverable_page)
                    .then_some(employee_job_title)
                    .flatten()
                    .map(|job_title| {
                        div()
                            .h(px(22.0))
                            .max_w(px(180.0))
                            .px(px(6.0))
                            .rounded(px(8.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(theme.overlay)
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(icon(
                                session
                                    .and_then(|session| {
                                        self.boss_ui
                                            .employee_icons
                                            .get(&session.id)
                                            .copied()
                                            .flatten()
                                    })
                                    .map(crate::custom_commands::icon_path)
                                    .unwrap_or_else(|| super::boss::job_title_icon(job_title)),
                                11.0,
                                theme.text_tertiary,
                            ))
                            .child(div().min_w_0().truncate().child(job_title.clone()))
                    }),
            )
            .children(agent_preset_label.map(|label| {
                div()
                    .h(px(22.0))
                    .max_w(px(180.0))
                    .px(px(6.0))
                    .rounded(px(8.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .bg(theme.overlay)
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(icon("icons/bot.svg", 10.5, theme.text_tertiary))
                    .child(div().min_w_0().truncate().child(SharedString::from(label)))
            }))
            // The environment's glyph only — the same icon the
            // access menu and its chip use, with the name on the
            // tooltip.
            .when(!environment.is_local(), |element| {
                let badge_label = match environment {
                    SessionEnvironment::Sandbox => tr!("sandbox.badge"),
                    SessionEnvironment::Cloud => tr!(
                        "sandbox.cloud_badge",
                        provider = session
                            .map(|session| session.provider.display_name())
                            .unwrap_or_default()
                    ),
                    SessionEnvironment::Local => unreachable!("filtered above"),
                };
                element.child(
                    div()
                        .id("environment-badge")
                        .h(px(22.0))
                        .w(px(22.0))
                        .rounded(px(8.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.overlay)
                        .child(icon(environment.icon(), 11.0, theme.text_secondary))
                        .tooltip(Tooltip::text(badge_label)),
                )
            })
            .when(
                session_surface && session.is_some_and(|session| session.incognito),
                |element| {
                    element.child(
                        div()
                            .id("incognito-badge")
                            .h(px(22.0))
                            .w(px(22.0))
                            .rounded(px(8.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme.overlay)
                            .child(icon("icons/ghost.svg", 11.0, theme.text_secondary))
                            .tooltip(Tooltip::text(tr!("session.incognito"))),
                    )
                },
            );
        if let Some((_, controls)) = rush {
            return header
                .child(title)
                .child(div().flex_1())
                .child(controls)
                .into_any_element();
        }
        header
            .child(self.window_drag_region(title, cx))
            .child(
                self.window_drag_region(
                    div().id("header-center-drag-region").h_full().flex_1(),
                    cx,
                ),
            )
            .child(self.render_background_work_summary(cx))
            .children(self.render_reclaim_indicator(window, cx))
            .when(!self.right_panel_slot_visible(), |element| {
                element
                    .when(self.fps_counter_visible, |element| {
                        element.child(self.render_fps_counter(cx))
                    })
                    .child(self.render_panel_toggles(cx))
            })
            .into_any_element()
    }

    // ── Empty states ───────────────────────────────────────────────────────

    pub(super) fn render_empty_state(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        if self.selected_project().is_none() {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px_8()
                .pb(px(46.0))
                .child(goddard_logo(&theme))
                .child(
                    div()
                        .mt(px(16.0))
                        .text_size(sp(20.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(tr_cow!("onboarding.open_project_to_begin")),
                )
                .child(
                    div()
                        .mt(px(8.0))
                        .max_w(px(380.0))
                        .text_center()
                        .text_size(sp(12.5))
                        .line_height(sp(19.0))
                        .text_color(theme.text_tertiary)
                        .child(tr_cow!("onboarding.description")),
                )
                .child(
                    div()
                        .mt(px(20.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .tab_index(0)
                        .tab_group()
                        .tab_stop(false)
                        .child(
                            div()
                                .id("onboarding-add-project")
                                .track_focus(&self.onboarding_add_project_focus)
                                .tab_index(0)
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .h(px(32.0))
                                .px(px(14.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .cursor_default()
                                .bg(theme.inverse)
                                .text_color(theme.on_inverse)
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .hover(|element| element.opacity(0.9))
                                .active(|element| element.opacity(0.8))
                                .child(tr_cow!("onboarding.open_project_folder"))
                                .on_click(cx.listener(|this, _, _, cx| this.add_project(cx)))
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.add_project(cx);
                                        cx.stop_propagation();
                                    }
                                })),
                        )
                        .child(
                            div()
                                .id("onboarding-projectless")
                                .track_focus(&self.onboarding_projectless_focus)
                                .tab_index(1)
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .h(px(30.0))
                                .px(px(12.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .cursor_default()
                                .text_color(theme.text_secondary)
                                .text_size(sp(12.5))
                                .hover(|element| element.bg(theme.overlay))
                                .child(icon("icons/x.svg", 11.0, theme.text_tertiary))
                                .child(tr_cow!("project.no_project"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create_projectless_session(cx);
                                }))
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        this.create_projectless_session(cx);
                                        cx.stop_propagation();
                                    }
                                })),
                        ),
                );
        }
        let projectless_selected = self.selected_project().is_some_and(Project::is_projectless);
        let project_name = self
            .selected_project()
            .map(|project| {
                if project.is_projectless() {
                    tr!("project.without_a_project")
                } else {
                    project.display_name()
                }
            })
            .unwrap_or_else(|| tr!("project.your_project"));
        let project_selector = self.render_new_task_project_picker(project_name, cx);
        let sync_notice = self.render_sync_notice(cx);
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_8()
            // Centering splits added space, so twice the header height drops
            // the hero by the bar's full height.
            .pt(px(HEADER_HEIGHT * 2.0))
            .pb(px(52.0))
            .child(goddard_logo(&theme))
            .child(
                div()
                    .mt(px(14.0))
                    .flex()
                    .items_baseline()
                    .text_size(sp(20.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .when(projectless_selected, |element| {
                        element.child(tr_cow!("onboarding.what_should_we_build"))
                    })
                    .when(!projectless_selected, |element| {
                        element
                            .child(tr_cow!("onboarding.what_should_we_build_in"))
                            .child(project_selector)
                            .child(tr_cow!("onboarding.question_mark"))
                    }),
            )
            .child(
                div()
                    .h(px(38.0))
                    .flex_none()
                    .when_some(sync_notice, |element, notice| element.child(notice)),
            )
    }

    fn render_new_task_project_picker(
        &mut self,
        project_name: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_project_id = self.state.selected_project;
        let handle = self.project_picker_handle("empty-state-project", cx);
        let projects = if handle.is_open() {
            self.state
                .projects
                .iter()
                .filter(|project| !project.is_projectless())
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let trigger = ProjectNameSelector::new("empty-state-project", project_name)
            .selected(handle.is_open());
        self.render_task_project_picker(
            trigger,
            &handle,
            MenuAlign::BelowLeft,
            ProjectPickerVariant::NewTask,
            projects,
            selected_project_id,
            true,
            cx,
        )
    }
}

/// Boss state and the session catalog arrive independently. Either channel's
/// finalization stamp removes the row immediately, before grace-period archival.
fn sidebar_planning_session_visible(
    session: &AgentSession,
    state: Option<&waku_client::boss::BossState>,
) -> bool {
    session.archived_at.is_none()
        && session
            .planning
            .as_ref()
            .is_some_and(|planning| planning.finalized_at.is_none())
        && !state.is_some_and(|state| {
            state
                .planning
                .iter()
                .any(|plan| plan.session_id == session.id && plan.finalized_at.is_some())
        })
}

pub(super) fn localized_session_title(session: &AgentSession) -> String {
    let title = session.display_title();
    if title == AgentSession::DEFAULT_TITLE {
        tr!("session.new_task")
    } else {
        title.to_owned()
    }
}

pub(super) fn sidebar_session_selected(
    selected_session: Option<Uuid>,
    pending_session: Option<Uuid>,
    session_id: Uuid,
) -> bool {
    pending_session.map_or(selected_session == Some(session_id), |pending| {
        pending == session_id
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_client::boss::{BossDeliverable, BossIdentity, BossResourcePolicy, BossState};

    #[test]
    fn older_task_preview_keeps_unread_and_selected_rows_in_order() {
        let make_task = || AgentSession::new(Uuid::nil(), ProviderKind::Codex);
        let usual = make_task();
        let hidden = make_task();
        let unread = make_task();
        let selected = make_task();
        let (visible, fold) = sidebar_older_task_rows(
            &[&usual, &hidden, &unread, &selected],
            |_| 0,
            1,
            false,
            1,
            |id| id == unread.id || id == selected.id,
        );

        assert_eq!(visible, vec![usual.id, unread.id, selected.id]);
        assert!(matches!(fold, Some(SidebarFold::OlderTasks(1))));
    }

    #[test]
    fn employee_avatar_gate_reveals_on_raster_deadline_and_never_rehides() {
        let id = Uuid::new_v4();
        let now = Instant::now();
        let mut waits = HashMap::new();
        let mut released = HashSet::new();
        // A missing raster arms the wait once and withholds the row.
        assert_eq!(
            sidebar_employee_avatar_gate(&mut waits, &mut released, id, false, now),
            SidebarEmployeeAvatarGate::Waiting { fresh: true }
        );
        // Polls inside the window keep waiting without re-arming.
        assert_eq!(
            sidebar_employee_avatar_gate(&mut waits, &mut released, id, false, now),
            SidebarEmployeeAvatarGate::Waiting { fresh: false }
        );
        // The raster landing reveals the row.
        assert_eq!(
            sidebar_employee_avatar_gate(&mut waits, &mut released, id, true, now),
            SidebarEmployeeAvatarGate::Ready
        );
        // Once revealed a later cache miss never re-hides the row.
        assert_eq!(
            sidebar_employee_avatar_gate(&mut waits, &mut released, id, false, now),
            SidebarEmployeeAvatarGate::Ready
        );

        // A render that never lands still reveals on its deadline.
        let other = Uuid::new_v4();
        assert_eq!(
            sidebar_employee_avatar_gate(&mut waits, &mut released, other, false, now),
            SidebarEmployeeAvatarGate::Waiting { fresh: true }
        );
        assert_eq!(
            sidebar_employee_avatar_gate(
                &mut waits,
                &mut released,
                other,
                false,
                now + SIDEBAR_EMPLOYEE_AVATAR_WAIT,
            ),
            SidebarEmployeeAvatarGate::Ready
        );
        assert!(released.contains(&other));
        assert!(waits.is_empty());
    }

    #[test]
    fn sidebar_group_header_status_distinguishes_queued_work_from_running() {
        use SidebarGroupHeaderStatus::*;

        assert_eq!(sidebar_group_header_status(false, false, 0), None);
        assert_eq!(sidebar_group_header_status(false, false, 1), Queued);
        assert_eq!(sidebar_group_header_status(false, false, 2), Queued);
        assert_eq!(sidebar_group_header_status(false, true, 1), Working);
        assert_eq!(sidebar_group_header_status(false, true, 0), Working);
        assert_eq!(sidebar_group_header_status(true, false, 0), Unread);
        assert_eq!(sidebar_group_header_status(true, false, 2), Unread);
        assert_eq!(sidebar_group_header_status(true, true, 2), Unread);
    }

    #[test]
    fn planning_sidebar_hides_finalized_plans_from_either_sync_channel() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        assert!(!sidebar_planning_session_visible(&session, None));
        session.planning = Some(crate::model::SessionPlanning {
            plan_file: "plans/auth.md".into(),
            idea: "Auth".into(),
            label: waku_client::WireTranslation::new("boss.planning_label", []),
            finalized_at: None,
        });
        // A new draft may reach the catalog before the boss state.
        assert!(sidebar_planning_session_visible(&session, None));
        let mut state = boss_state_with_deliverables(Vec::new());
        state.planning.push(waku_client::boss::BossPlan {
            approved_revisions: Vec::new(),
            id: Uuid::new_v4(),
            session_id: session.id,
            plan_file: "plans/auth.md".into(),
            idea: "Auth".into(),
            finalized_at: None,
            items: Vec::new(),
            outcome: None,
            history: Vec::new(),
        });
        assert!(sidebar_planning_session_visible(&session, Some(&state)));
        state.planning[0].finalized_at = Some(100);
        assert!(!sidebar_planning_session_visible(&session, Some(&state)));
        state.planning[0].finalized_at = None;
        session.planning.as_mut().unwrap().finalized_at = Some(100);
        assert!(!sidebar_planning_session_visible(&session, Some(&state)));
        assert!(!sidebar_planning_session_visible(&session, None));
        session.planning.as_mut().unwrap().finalized_at = None;
        session.archived_at = Some(100);
        assert!(!sidebar_planning_session_visible(&session, Some(&state)));
    }

    fn boss_state_with_deliverables(deliverables: Vec<BossDeliverable>) -> BossState {
        BossState {
            chat_prompts: Vec::new(),
            chat_timeline: Default::default(),
            chat_submissions: Vec::new(),
            chat_requests: Vec::new(),
            chat_events: Vec::new(),
            chat_appearances: Vec::new(),
            chat_read_position: None,
            counsel: Default::default(),
            employee_prompt_controls: Default::default(),
            identity: BossIdentity {
                id: Uuid::new_v4(),
                name: "Boss".into(),
                avatar_seed: String::new(),
                avatar_style: Default::default(),
            },
            persona_id: Uuid::new_v4(),
            employee_persona_id: None,
            specialist_persona_ids: Default::default(),
            persona_defaults: Default::default(),
            persona_default_notice: None,
            session_id: None,
            personas: Vec::new(),
            employees: Vec::new(),
            retired_employees: Default::default(),
            deliverables,
            goals_viewed_at: None,
            planning: Vec::new(),
            outcomes: Vec::new(),
            instruction_pins: Vec::new(),
            completion_reports: Vec::new(),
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

    #[test]
    fn collapsed_deliverables_unread_uses_current_sidebar_membership() {
        let now = 1_000_000_000;
        let key = waku_client::DaemonKey::Local;
        let deliverable = |updated_at, viewed_at| BossDeliverable {
            id: Uuid::new_v4(),
            name: String::new(),
            path: String::new(),
            source_path: None,
            directory: false,
            created_at: updated_at,
            updated_at,
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at,
            plan_id: None,
        };
        let unread = deliverable(now, None);
        let read = deliverable(now, Some(now));
        let stale = deliverable(now - SIDEBAR_DELIVERABLE_RECENT_SECS, None);
        let mut archived = deliverable(now, None);
        archived.archived_at = Some(now);
        let mut plan_document = deliverable(now, None);
        plan_document.plan_id = Some(Uuid::new_v4());
        let mut dormant = deliverable(now - SIDEBAR_DELIVERABLE_RECENT_SECS, None);
        dormant.dormant_at = Some(now);
        let states = HashMap::from([(
            key,
            boss_state_with_deliverables(vec![
                unread.clone(),
                read.clone(),
                stale,
                archived,
                plan_document,
                dormant.clone(),
            ]),
        )]);

        let (live, dormant_members) = sidebar_recent_deliverables(&states, now);
        assert!(sidebar_deliverables_have_unread(&states, &live, &[]));
        assert!(!sidebar_deliverables_have_unread(
            &states,
            &[(key, read.id)],
            &[]
        ));
        assert!(!sidebar_deliverables_have_unread(&states, &[], &[]));
        assert!(sidebar_deliverables_have_unread(
            &states,
            &[],
            &dormant_members
        ));
    }

    #[test]
    fn recent_deliverables_stay_within_a_day_sorted_newest_first() {
        let now = 1_000_000_000;
        let deliverable = |age: u64| BossDeliverable {
            id: Uuid::new_v4(),
            name: String::new(),
            path: String::new(),
            source_path: None,
            directory: false,
            created_at: now - age,
            updated_at: now - age,
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            plan_id: None,
        };
        let hour = 3600;
        let fresh = deliverable(hour);
        let older = deliverable(2 * hour);
        let edge = deliverable(SIDEBAR_DELIVERABLE_RECENT_SECS - 1);
        let expired = deliverable(SIDEBAR_DELIVERABLE_RECENT_SECS);
        let remote = waku_client::DaemonKey::Remote(Uuid::new_v4());
        let remote_fresh = deliverable(30 * 60);
        let mut states = HashMap::new();
        states.insert(
            waku_client::DaemonKey::Local,
            boss_state_with_deliverables(vec![older.clone(), expired, edge.clone(), fresh.clone()]),
        );
        // A second host's deliverables merge into the same newest-first ordering.
        states.insert(
            remote,
            boss_state_with_deliverables(vec![remote_fresh.clone()]),
        );
        let (live, dormant) = sidebar_recent_deliverables(&states, now);
        assert_eq!(
            live,
            vec![
                (remote, remote_fresh.id),
                (waku_client::DaemonKey::Local, fresh.id),
                (waku_client::DaemonKey::Local, older.id),
                (waku_client::DaemonKey::Local, edge.id),
            ]
        );
        assert!(dormant.is_empty());
    }

    #[test]
    fn deliverable_flags_gate_the_recency_window() {
        let now = 1_000_000_000;
        let stale = SIDEBAR_DELIVERABLE_RECENT_SECS + 1;
        let pinned = BossDeliverable {
            id: Uuid::new_v4(),
            name: String::new(),
            path: String::new(),
            source_path: None,
            directory: false,
            created_at: now - stale,
            updated_at: now - stale,
            pinned_at: Some(now),
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            plan_id: None,
        };
        let mut swept = pinned.clone();
        swept.id = Uuid::new_v4();
        swept.pinned_at = None;
        swept.dormant_at = Some(now);
        let mut archived = pinned.clone();
        archived.id = Uuid::new_v4();
        archived.pinned_at = None;
        archived.dormant_at = None;
        archived.archived_at = Some(now);
        // A pin outranks a sweep: the pinned-dormant row stays live — and
        // its newer publish wins the pinned tier's recency ordering.
        let mut pinned_and_swept = pinned.clone();
        pinned_and_swept.id = Uuid::new_v4();
        pinned_and_swept.dormant_at = Some(now);
        pinned_and_swept.updated_at += 1;
        let fresh = BossDeliverable {
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            ..pinned.clone()
        };
        let fresh = BossDeliverable {
            id: Uuid::new_v4(),
            updated_at: now,
            created_at: now,
            ..fresh
        };
        let mut states = HashMap::new();
        states.insert(
            waku_client::DaemonKey::Local,
            boss_state_with_deliverables(vec![
                swept.clone(),
                archived,
                pinned_and_swept.clone(),
                fresh.clone(),
                pinned.clone(),
            ]),
        );
        let (live, dormant) = sidebar_recent_deliverables(&states, now);
        assert_eq!(
            live,
            vec![
                (waku_client::DaemonKey::Local, pinned_and_swept.id),
                (waku_client::DaemonKey::Local, pinned.id),
                (waku_client::DaemonKey::Local, fresh.id),
            ]
        );
        assert_eq!(dormant, vec![(waku_client::DaemonKey::Local, swept.id)]);
    }

    /// A plan document's published snapshot belongs to its planning flow,
    /// so a `plan_id` record never lists — pinned or dormant state cannot
    /// surface it either. Ordinary Markdown deliverables still list.
    #[test]
    fn plan_document_deliverables_never_list_in_the_sidebar() {
        let now = 1_000_000_000;
        let plan_id = Uuid::new_v4();
        let deliverable = || BossDeliverable {
            id: Uuid::new_v4(),
            name: String::new(),
            path: String::new(),
            source_path: None,
            directory: false,
            created_at: now,
            updated_at: now,
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            plan_id: None,
        };
        let ordinary = deliverable();
        let mut plan_doc = deliverable();
        plan_doc.plan_id = Some(plan_id);
        let mut pinned_plan = deliverable();
        pinned_plan.plan_id = Some(plan_id);
        pinned_plan.pinned_at = Some(now);
        let mut swept_plan = deliverable();
        swept_plan.plan_id = Some(plan_id);
        swept_plan.dormant_at = Some(now);
        let mut states = HashMap::new();
        states.insert(
            waku_client::DaemonKey::Local,
            boss_state_with_deliverables(vec![ordinary.clone(), plan_doc, pinned_plan, swept_plan]),
        );
        let (live, dormant) = sidebar_recent_deliverables(&states, now);
        assert_eq!(live, vec![(waku_client::DaemonKey::Local, ordinary.id)]);
        assert!(dormant.is_empty());
    }

    #[test]
    fn jump_flash_uses_session_neighbors_across_group_headers() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let third = Uuid::from_u128(3);
        let rows = [
            SidebarRow::Session(first),
            SidebarRow::GroupSpacer,
            SidebarRow::Header(SidebarGroup::Date(SessionDateGroup::Yesterday)),
            SidebarRow::Session(second),
            SidebarRow::Session(third),
        ];
        assert!(!sidebar_jump_skips_session(&rows, Some(first), second));
        assert!(!sidebar_jump_skips_session(&rows, Some(third), second));
        assert!(sidebar_jump_skips_session(&rows, Some(first), third));
        assert!(sidebar_jump_skips_session(&rows, Some(third), first));
        assert!(!sidebar_jump_skips_session(&rows, None, third));
    }

    /// A remote host's tasks hide while it has never been online this app
    /// session; the first connect lists them, and a later drop keeps them —
    /// only the row's status glyph changes to unplugged. Local tasks never
    /// hide.
    #[test]
    fn remote_hosts_hide_sidebar_tasks_until_their_first_connect() {
        let host = Uuid::from_u128(7);
        let remote = waku_client::DaemonKey::Remote(host);

        assert!(!sidebar_task_visible_for_host(remote, |_| false, |_| false));
        assert!(sidebar_task_visible_for_host(remote, |_| true, |_| false));
        assert!(sidebar_task_visible_for_host(
            remote,
            |_| false,
            |seen| { seen == host }
        ));
        assert!(sidebar_task_visible_for_host(
            remote,
            |_| true,
            |seen| seen == host
        ));
        assert!(sidebar_task_visible_for_host(
            waku_client::DaemonKey::Local,
            |_| false,
            |_| false
        ));
    }

    #[test]
    fn planning_rows_count_as_session_rows_for_navigation() {
        let plan = Uuid::from_u128(1);
        let employee = Uuid::from_u128(2);
        let task = Uuid::from_u128(3);
        let rows = [
            SidebarRow::Boss(waku_client::DaemonKey::Local),
            SidebarRow::Planning(plan),
            SidebarRow::Employee(employee),
            SidebarRow::GroupSpacer,
            SidebarRow::Session(task),
        ];
        // The ⌘D walk reaches the planning row under the boss, and the
        // row-index and jump helpers treat it as a session throughout.
        assert_eq!(next_sidebar_session_in_rows(&rows, 0, |_| true), Some(plan));
        assert_eq!(sidebar_session_row_index(&rows, plan), Some(1));
        assert!(!sidebar_jump_skips_session(&rows, Some(plan), task));
        assert_eq!(
            sidebar_shortcut_target_ids(&rows).collect::<Vec<_>>(),
            vec![plan, task]
        );
    }

    #[test]
    fn date_groups_use_the_selected_local_day_start() {
        let local = |day, hour| {
            Local
                .with_ymd_and_hms(2026, 10, day, hour, 0, 0)
                .earliest()
                .unwrap()
        };
        let now = local(27, 12);
        for hour in 0..=6 {
            let dates = SidebarDateContext::new(now, hour);
            let today = local(27, hour).timestamp() as u64;
            let yesterday = local(26, hour).timestamp() as u64;
            assert_eq!(session_date_group(today, dates), SessionDateGroup::Today);
            assert_eq!(
                session_date_group(today - 1, dates),
                SessionDateGroup::Yesterday
            );
            assert_eq!(
                session_date_group(yesterday, dates),
                SessionDateGroup::Yesterday
            );
            assert_eq!(
                session_date_group(yesterday - 1, dates),
                SessionDateGroup::Last7Days
            );
            assert_eq!(
                next_sidebar_day_start(dates.now, hour),
                Some(local(28, hour).timestamp() as u64)
            );

            // Until the selected hour, the preceding evening remains Today.
            let before = DateTime::from_timestamp(today as i64 - 1, 0)
                .unwrap()
                .with_timezone(&Local);
            let before = SidebarDateContext::new(before, hour);
            assert_eq!(
                session_date_group(yesterday, before),
                SessionDateGroup::Today
            );
            assert_eq!(next_sidebar_day_start(before.now, hour), Some(today));
        }
    }

    #[test]
    fn date_groups_keep_rolling_older_ages_across_year_and_dst_boundaries() {
        for now in [
            Local.with_ymd_and_hms(2026, 11, 2, 10, 0, 0),
            Local.with_ymd_and_hms(2027, 1, 1, 5, 0, 0),
            Local.with_ymd_and_hms(2026, 3, 9, 10, 0, 0),
        ] {
            let now = now.earliest().unwrap();
            let dates = SidebarDateContext::new(now, 4);
            for (age, expected) in [
                (3 * 86_400, SessionDateGroup::Last7Days),
                (7 * 86_400 - 1, SessionDateGroup::Last7Days),
                (7 * 86_400, SessionDateGroup::Last30Days),
                (30 * 86_400 - 1, SessionDateGroup::Last30Days),
            ] {
                assert_eq!(session_date_group(dates.now - age, dates), expected);
            }
            for age in [30, 365] {
                let timestamp = dates.now - age * 86_400;
                let local = DateTime::from_timestamp(timestamp as i64, 0)
                    .unwrap()
                    .with_timezone(&Local);
                let expected = if local.year() == dates.calendar_year {
                    SessionDateGroup::ThisYear
                } else {
                    SessionDateGroup::More
                };
                assert_eq!(session_date_group(timestamp, dates), expected);
            }
            assert_eq!(
                session_date_group(dates.now + 86_400, dates),
                SessionDateGroup::Today
            );
        }
    }

    #[test]
    fn sidebar_day_start_wakes_follow_local_calendar_through_dst() {
        // A local day can be shorter or longer than 24 elapsed hours.
        for (month, day) in [(3, 7), (11, 1), (12, 31)] {
            let now = Local
                .with_ymd_and_hms(2026, month, day, 4, 0, 0)
                .earliest()
                .unwrap();
            let tomorrow = now
                .date_naive()
                .succ_opt()
                .unwrap()
                .and_hms_opt(4, 0, 0)
                .unwrap();
            let expected = Local
                .from_local_datetime(&tomorrow)
                .earliest()
                .unwrap()
                .timestamp() as u64;
            assert_eq!(
                next_sidebar_day_start(now.timestamp() as u64, 4),
                Some(expected)
            );
        }
        // In zones with a spring gap at 2 AM, that boundary starts at 3 AM.
        let missing = NaiveDate::from_ymd_opt(2026, 3, 8)
            .unwrap()
            .and_hms_opt(2, 0, 0)
            .unwrap();
        if matches!(
            Local.from_local_datetime(&missing),
            chrono::LocalResult::None
        ) {
            let before = Local
                .with_ymd_and_hms(2026, 3, 8, 1, 59, 59)
                .earliest()
                .unwrap();
            let after = Local
                .with_ymd_and_hms(2026, 3, 8, 3, 0, 0)
                .earliest()
                .unwrap();
            assert_eq!(
                next_sidebar_day_start(before.timestamp() as u64, 2),
                Some(after.timestamp() as u64)
            );
        }
    }

    #[test]
    fn draft_preview_flattens_the_composer_text_to_one_line() {
        fn text_draft(text: &str) -> crate::persistence::ComposerDraft {
            crate::persistence::ComposerDraft {
                text: text.to_owned(),
                attachments: Vec::new(),
                annotations: Vec::new(),
                inline_atoms: Vec::new(),
            }
        }

        let session = AgentSession::new(Uuid::from_u128(1), ProviderKind::Codex);
        let key = crate::persistence::ComposerDraftKey::for_session(&session);
        let mut drafts = ComposerDrafts::default();
        assert_eq!(sidebar_draft_preview(&drafts, &session), None);

        drafts.set(key, text_draft("  first line\n\tsecond   line  "));
        assert_eq!(
            sidebar_draft_preview(&drafts, &session),
            Some(SharedString::from("first line second line"))
        );

        // Whitespace-only text still reads as no draft.
        drafts.set(key, text_draft(" \n\t "));
        assert_eq!(sidebar_draft_preview(&drafts, &session), None);
    }

    #[test]
    fn employee_purpose_groups_keep_unknown_work_visible() {
        use waku_protocol::boss::EmployeePurpose;
        for (purpose, group) in [
            (Some(EmployeePurpose::Building), SidebarGroup::Outcomes),
            (Some(EmployeePurpose::Helping), SidebarGroup::Errands),
            (None, SidebarGroup::Employees),
        ] {
            assert_eq!(sidebar_purpose_group(purpose, false), group);
            assert_eq!(sidebar_purpose_group(purpose, true), SidebarGroup::Waiting);
            assert_eq!(SidebarGroup::from_persisted(group.persisted()), Some(group));
            let employee = Uuid::new_v4();
            let mut rows = Vec::new();
            append_sidebar_employee_group(
                &mut rows,
                group,
                waku_client::DaemonKey::Local,
                &[],
                &[employee],
                false,
                0,
            );
            assert!(rows.contains(&SidebarRow::Employee(employee)));
            rows.clear();
            append_sidebar_employee_group(
                &mut rows,
                group,
                waku_client::DaemonKey::Local,
                &[employee],
                &[],
                true,
                0,
            );
            assert!(rows.contains(&SidebarRow::Header(group)));
            assert!(!rows.contains(&SidebarRow::Employee(employee)));
        }
    }

    #[test]
    fn expired_employee_groups_fold_without_overwriting_manual_choices() {
        let group = SidebarGroup::Outcomes;
        let mut folds = SidebarEmployeeFolds::default();
        let mut manual = HashSet::new();
        folds.refresh([]);
        assert!(!folds.is_collapsed(group, &manual));

        // The last live employee expires: member rows fold behind the header.
        folds.refresh([(group, true)]);
        let mut rows = Vec::new();
        append_sidebar_employee_group(
            &mut rows,
            group,
            waku_client::DaemonKey::Local,
            &[],
            &[Uuid::from_u128(1)],
            folds.is_collapsed(group, &manual),
            0,
        );
        assert_eq!(rows, vec![SidebarRow::Header(group)]);

        // A live arrival clears only the automatic fold.
        folds.refresh([(group, true), (group, false)]);
        assert!(!folds.is_collapsed(group, &manual));
        folds.refresh([(group, true)]);
        manual.insert(group);
        folds.refresh([(group, true), (group, false)]);
        assert!(folds.is_collapsed(group, &manual));
        manual.clear();

        // Opening an expired group survives unrelated snapshot refreshes.
        folds.refresh([(group, true)]);
        folds.collapsed.remove(&group);
        folds.refresh([(group, true), (SidebarGroup::Employees, true)]);
        assert!(!folds.is_collapsed(group, &manual));
        assert!(folds.is_collapsed(SidebarGroup::Employees, &manual));

        // A new live-to-expired transition folds it again.
        folds.refresh([]);
        folds.refresh([(group, true)]);
        assert!(folds.is_collapsed(group, &manual));
    }

    #[test]
    fn employee_group_fold_hides_members_and_keeps_stable_order() {
        let key = waku_client::DaemonKey::Local;
        let active = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let idle = [Uuid::from_u128(3), Uuid::from_u128(4), Uuid::from_u128(5)];

        // A collapsed group renders only its header —
        // every member hides behind the fold.
        let mut rows = Vec::new();
        append_sidebar_employee_group(
            &mut rows,
            SidebarGroup::Errands,
            key,
            &active,
            &idle,
            true,
            0,
        );
        assert_eq!(rows, vec![SidebarRow::Header(SidebarGroup::Errands)]);

        // Expanded lists the working members, then the revealed finished
        // tail, then the fold row for what stays hidden.
        rows.clear();
        append_sidebar_employee_group(
            &mut rows,
            SidebarGroup::Errands,
            key,
            &active,
            &idle,
            false,
            0,
        );
        assert_eq!(
            rows,
            vec![
                SidebarRow::Header(SidebarGroup::Errands),
                SidebarRow::Employee(active[0]),
                SidebarRow::Employee(active[1]),
                SidebarRow::ErrandsShowMore(key),
            ]
        );

        // An all-finished group still shows its freshest employee ahead of
        // the fold.
        rows.clear();
        append_sidebar_employee_group(&mut rows, SidebarGroup::Outcomes, key, &[], &idle, false, 0);
        assert_eq!(
            rows,
            vec![
                SidebarRow::Header(SidebarGroup::Outcomes),
                SidebarRow::Employee(idle[0]),
                SidebarRow::BossShowMore(key),
            ]
        );

        // An empty Waiting group emits nothing at all.
        rows.clear();
        append_sidebar_employee_group(&mut rows, SidebarGroup::Waiting, key, &[], &[], false, 0);
        assert!(rows.is_empty());

        assert_eq!(
            SidebarGroup::from_persisted(SidebarGroup::Errands.persisted()),
            Some(SidebarGroup::Errands)
        );
        assert_eq!(
            SidebarGroup::from_persisted(SidebarGroup::Outcomes.persisted()),
            Some(SidebarGroup::Outcomes)
        );
        assert_eq!(
            SidebarGroup::from_persisted(SidebarGroup::Waiting.persisted()),
            Some(SidebarGroup::Waiting)
        );
        assert_eq!(
            SidebarGroup::from_persisted(SidebarGroup::Planning.persisted()),
            Some(SidebarGroup::Planning)
        );
    }

    #[test]
    fn collapsed_employee_group_header_previews_member_faces() {
        let mut identities = HashMap::new();
        let mut member_ids = Vec::new();
        for n in 0..7u128 {
            let id = Uuid::from_u128(n + 1);
            member_ids.push(id);
            identities.insert(
                id,
                BossIdentity {
                    id,
                    name: format!("Employee {n}"),
                    avatar_seed: format!("seed-{n}"),
                    avatar_style: Default::default(),
                },
            );
        }
        let members = |count: usize| member_ids[..count].to_vec();

        // No members paints no strip; one to four paint in roster order
        // with nothing omitted.
        let (faces, omitted) = collapsed_employee_avatar_strip(&[], &identities, &HashSet::new());
        assert!(faces.is_empty());
        assert_eq!(omitted, 0);
        for count in 1..=SIDEBAR_COLLAPSED_GROUP_AVATARS {
            let (faces, omitted) =
                collapsed_employee_avatar_strip(&members(count), &identities, &HashSet::new());
            assert_eq!(
                faces.iter().map(|(face, _)| face.id).collect::<Vec<_>>(),
                members(count)
            );
            assert_eq!(omitted, 0);
        }

        // Past four, the header's tail counts the members left out.
        for (count, expected_omitted) in [(5, 1), (6, 2), (7, 3)] {
            let (faces, omitted) =
                collapsed_employee_avatar_strip(&members(count), &identities, &HashSet::new());
            assert_eq!(faces.len(), SIDEBAR_COLLAPSED_GROUP_AVATARS);
            assert_eq!(omitted, expected_omitted);
        }

        // A member without an identity can't paint a face — it counts
        // toward the tail rather than leaving a gap in the strip.
        let mut mixed = members(4);
        mixed.push(Uuid::from_u128(99));
        let (faces, omitted) =
            collapsed_employee_avatar_strip(&mixed, &identities, &HashSet::new());
        assert_eq!(faces.len(), 4);
        assert_eq!(omitted, 1);

        // Expired members retain roster order, share the face limit and
        // overflow count, and carry the faded marker even in an all-expired group.
        let expired = HashSet::from([member_ids[0], member_ids[5], Uuid::from_u128(99)]);
        let mut mixed = members(7);
        mixed.push(Uuid::from_u128(99));
        let (faces, omitted) = collapsed_employee_avatar_strip(&mixed, &identities, &expired);
        assert_eq!(
            faces.iter().map(|(face, _)| face.id).collect::<Vec<_>>(),
            members(4)
        );
        assert_eq!(
            faces.iter().map(|(_, faded)| *faded).collect::<Vec<_>>(),
            vec![true, false, false, false]
        );
        assert_eq!(omitted, 4);
        let expired = member_ids.iter().copied().collect();
        let (faces, omitted) = collapsed_employee_avatar_strip(&members(7), &identities, &expired);
        assert_eq!(faces.len(), SIDEBAR_COLLAPSED_GROUP_AVATARS);
        assert!(faces.iter().all(|(_, faded)| *faded));
        assert_eq!(omitted, 3);

        // The strip rides the header the fold already leaves behind: a
        // collapsed employee group still emits only its header.
        let mut rows = Vec::new();
        append_sidebar_employee_group(
            &mut rows,
            SidebarGroup::Employees,
            waku_client::DaemonKey::Local,
            &members(2),
            &members(4)[2..],
            true,
            0,
        );
        assert_eq!(rows, vec![SidebarRow::Header(SidebarGroup::Employees)]);
    }

    #[test]
    fn ungrouped_roster_keeps_planning_first_and_all_employees_without_headers() {
        let planning = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let employees = [Uuid::from_u128(3), Uuid::from_u128(4), Uuid::from_u128(5)];
        let mut rows = Vec::new();
        append_sidebar_ungrouped_roster(&mut rows, &planning, employees.into_iter());
        assert_eq!(
            rows,
            vec![
                SidebarRow::Planning(planning[0]),
                SidebarRow::Planning(planning[1]),
                SidebarRow::Employee(employees[0]),
                SidebarRow::Employee(employees[1]),
                SidebarRow::Employee(employees[2]),
            ]
        );
    }

    /// The boss's planning section folds like an employee group: the
    /// header survives a collapse, every draft row
    /// hides behind the fold, and an empty roster emits nothing.
    #[test]
    fn planning_group_fold_hides_sessions_and_keeps_stable_order() {
        let sessions = [Uuid::from_u128(1), Uuid::from_u128(2)];

        let mut rows = Vec::new();
        append_sidebar_planning_group(&mut rows, &sessions, false);
        assert_eq!(
            rows,
            vec![
                SidebarRow::Header(SidebarGroup::Planning),
                SidebarRow::Planning(sessions[0]),
                SidebarRow::Planning(sessions[1]),
            ]
        );

        rows.clear();
        append_sidebar_planning_group(&mut rows, &sessions, true);
        assert_eq!(rows, vec![SidebarRow::Header(SidebarGroup::Planning)]);

        rows.clear();
        append_sidebar_planning_group(&mut rows, &[], false);
        assert!(rows.is_empty());
    }

    /// The listing gate every employee group applies: a dismissed or
    /// session-archived roster member stays off the sidebar while a live
    /// or catalog-missing one still lists.
    #[test]
    fn archived_employees_leave_the_sidebar_listing() {
        let listed = Uuid::from_u128(1);
        let archived = Uuid::from_u128(2);
        let dismissed = Uuid::from_u128(3);
        let missing = Uuid::from_u128(4);
        let mut listed_session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        listed_session.id = listed;
        listed_session.begin_turn("work");
        let mut archived_session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        archived_session.id = archived;
        archived_session.begin_turn("work");
        archived_session.archived_at = Some(1);
        let sessions = [listed_session, archived_session];
        let dismissed_set = std::collections::BTreeSet::from([dismissed]);

        assert!(sidebar_employee_shown(
            &listed,
            &sessions,
            &dismissed_set,
            false
        ));
        assert!(!sidebar_employee_shown(
            &archived,
            &sessions,
            &dismissed_set,
            false
        ));
        assert!(!sidebar_employee_shown(
            &dismissed,
            &sessions,
            &dismissed_set,
            false
        ));
        assert!(sidebar_employee_shown(
            &missing,
            &sessions,
            &dismissed_set,
            false
        ));
    }

    #[test]
    fn resumed_employees_reappear_while_queued_and_after_admission() {
        use waku_client::boss::EmployeeLifecycle;
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("previous assignment");
        session.archived_at = Some(1);
        let id = session.id;
        let sessions = [session];
        let dismissed = std::collections::BTreeSet::from([id]);
        for lifecycle in [
            EmployeeLifecycle::Queued,
            EmployeeLifecycle::Dispatching,
            EmployeeLifecycle::Working,
            EmployeeLifecycle::Expired,
        ] {
            let live = lifecycle != EmployeeLifecycle::Expired;
            assert_eq!(
                sidebar_employee_shown(&id, &sessions, &dismissed, live),
                live,
                "{lifecycle:?}"
            );
            let mut rows = Vec::new();
            let active = if live { vec![id] } else { vec![] };
            append_sidebar_employee_group(
                &mut rows,
                SidebarGroup::Employees,
                waku_client::DaemonKey::Local,
                &active,
                &[],
                false,
                0,
            );
            assert_eq!(
                rows.iter()
                    .any(|row| matches!(row, SidebarRow::Employee(member) if *member == id)),
                live
            );
        }
    }

    #[test]
    fn collapsed_sidebar_group_keeps_only_its_header_and_spacer() {
        let sessions = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let group = SidebarGroup::Date(SessionDateGroup::Today);
        let mut expanded = Vec::new();
        append_sidebar_group_rows(&mut expanded, group, &sessions, false, None);
        assert_eq!(
            expanded,
            vec![
                SidebarRow::Header(group),
                SidebarRow::Session(sessions[0]),
                SidebarRow::Session(sessions[1]),
                SidebarRow::CollapsibleGroupSpacer { collapsed: false },
            ]
        );

        let mut collapsed = Vec::new();
        append_sidebar_group_rows(&mut collapsed, group, &sessions, true, None);
        assert_eq!(
            collapsed,
            vec![
                SidebarRow::Header(group),
                SidebarRow::CollapsibleGroupSpacer { collapsed: true },
            ]
        );
        assert_eq!(
            sidebar_row_height(SidebarRow::CollapsibleGroupSpacer { collapsed: true }, 14.),
            px(SIDEBAR_GROUP_HEADER_BOTTOM_GAP),
        );
        assert_eq!(
            sidebar_row_height(SidebarRow::CollapsibleGroupSpacer { collapsed: false }, 14.),
            px(SIDEBAR_GROUP_SPACER_HEIGHT),
        );
    }

    #[test]
    fn shortcut_targets_follow_visible_row_order() {
        let sessions = (0..12u128).map(Uuid::from_u128).collect::<Vec<_>>();
        let rows = [
            vec![SidebarRow::Search, SidebarRow::Header(SidebarGroup::Pinned)],
            sessions.iter().copied().map(SidebarRow::Session).collect(),
            vec![SidebarRow::GroupSpacer],
        ]
        .concat();

        let targets = sidebar_shortcut_target_ids(&rows)
            .take(SIDEBAR_SHORTCUT_TARGET_COUNT)
            .collect::<Vec<_>>();
        assert_eq!(targets, sessions[..SIDEBAR_SHORTCUT_TARGET_COUNT]);
    }

    #[test]
    fn collapsed_groups_contribute_no_shortcut_targets() {
        let sessions = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let mut rows = Vec::new();
        append_sidebar_group_rows(&mut rows, SidebarGroup::Pinned, &sessions, true, None);
        assert_eq!(sidebar_shortcut_target_ids(&rows).count(), 0);
    }

    #[test]
    fn hidden_project_sessions_keep_a_keyboard_reveal_row() {
        let group = SidebarGroup::Project(Uuid::from_u128(1));
        let mut expanded = Vec::new();
        append_sidebar_group_rows(&mut expanded, group, &[], false, Some(SidebarFold::More));
        assert_eq!(
            expanded,
            vec![
                SidebarRow::Header(group),
                SidebarRow::ShowMore(group),
                SidebarRow::CollapsibleGroupSpacer { collapsed: false },
            ]
        );

        let mut collapsed = Vec::new();
        append_sidebar_group_rows(&mut collapsed, group, &[], true, Some(SidebarFold::More));
        assert_eq!(
            collapsed,
            vec![
                SidebarRow::Header(group),
                SidebarRow::CollapsibleGroupSpacer { collapsed: true },
            ]
        );
    }

    #[test]
    fn project_sessions_reveal_history_beyond_the_default_cap() {
        let sessions = (1..=50).map(Uuid::from_u128).collect::<Vec<_>>();

        let (initial, fold) =
            visible_group_rows(&sessions, &[], SIDEBAR_PROJECT_DEFAULT_VISIBLE, 0, 0);
        assert_eq!(initial, sessions[..SIDEBAR_PROJECT_DEFAULT_VISIBLE]);
        assert_eq!(fold, Some(SidebarFold::More));

        let (first_batch, fold) = visible_group_rows(
            &sessions,
            &[],
            SIDEBAR_PROJECT_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH,
            0,
        );
        assert_eq!(
            first_batch,
            sessions[..SIDEBAR_PROJECT_DEFAULT_VISIBLE + SIDEBAR_PROJECT_REVEAL_BATCH]
        );
        assert_eq!(fold, Some(SidebarFold::More));

        let (all_sessions, fold) = visible_group_rows(
            &sessions,
            &[],
            SIDEBAR_PROJECT_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH * 2,
            0,
        );
        assert_eq!(all_sessions, sessions);
        assert_eq!(fold, None);
    }

    #[test]
    fn dormant_sessions_stay_below_the_project_fold() {
        let live = (1..=50).map(Uuid::from_u128).collect::<Vec<_>>();
        let dormant = (100..=110).map(Uuid::from_u128).collect::<Vec<_>>();

        // Dormant rows never occupy the default slice — the fold row flips
        // to ShowDormant only once every live session is revealed.
        let (initial, fold) =
            visible_group_rows(&live, &dormant, SIDEBAR_PROJECT_DEFAULT_VISIBLE, 0, 0);
        assert_eq!(initial, live[..SIDEBAR_PROJECT_DEFAULT_VISIBLE]);
        assert_eq!(fold, Some(SidebarFold::More));

        let (all_live, fold) = visible_group_rows(
            &live,
            &dormant,
            SIDEBAR_PROJECT_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH * 2,
            0,
        );
        assert_eq!(all_live, live);
        assert_eq!(fold, Some(SidebarFold::Dormant));

        let (with_dormant, fold) = visible_group_rows(
            &live,
            &dormant,
            SIDEBAR_PROJECT_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH * 2,
            SIDEBAR_PROJECT_REVEAL_BATCH,
        );
        assert_eq!(with_dormant, [live.as_slice(), dormant.as_slice()].concat());
        assert_eq!(fold, None);

        // A project holding only dormant sessions shows nothing live — just
        // the dormant fold row.
        let (empty_live, fold) =
            visible_group_rows(&[], &dormant, SIDEBAR_PROJECT_DEFAULT_VISIBLE, 0, 0);
        assert!(empty_live.is_empty());
        assert_eq!(fold, Some(SidebarFold::Dormant));
    }

    #[test]
    fn deliverables_fold_live_rows_beyond_the_default_cap() {
        let now = 1_000_000_000;
        let deliverable = |age_hours: u64| BossDeliverable {
            id: Uuid::new_v4(),
            name: String::new(),
            path: String::new(),
            source_path: None,
            directory: false,
            created_at: now - age_hours * 3600,
            updated_at: now - age_hours * 3600,
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            plan_id: None,
        };
        // Five read live deliverables, a pinned row, one read overflow row,
        // one unread overflow row, and one swept row.
        let mut pinned = deliverable(6);
        pinned.pinned_at = Some(now);
        pinned.viewed_at = Some(pinned.updated_at);
        let mut read_overflow = deliverable(7);
        read_overflow.viewed_at = Some(read_overflow.updated_at);
        let unread_overflow = deliverable(8);
        let mut swept = deliverable(1);
        swept.id = Uuid::new_v4();
        swept.dormant_at = Some(now);
        let mut deliverables = (1..=5)
            .map(|age| {
                let mut item = deliverable(age);
                if age != 5 {
                    item.viewed_at = Some(item.updated_at);
                }
                item
            })
            .collect::<Vec<_>>();
        deliverables.push(pinned.clone());
        deliverables.push(read_overflow.clone());
        deliverables.push(unread_overflow.clone());
        deliverables.push(swept.clone());
        let mut states = HashMap::new();
        states.insert(
            waku_client::DaemonKey::Local,
            boss_state_with_deliverables(deliverables),
        );

        let (live, dormant) = sidebar_recent_deliverables(&states, now);
        let (visible, fold) = visible_deliverable_rows(
            &live,
            &dormant,
            &states,
            SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE,
            0,
            0,
        );
        // The pin is exempt from the five-row cap, and unread overflow stays
        // visible while the read overflow remains behind "Show more".
        assert_eq!(visible.len(), SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE + 2);
        assert_eq!(visible[0], (waku_client::DaemonKey::Local, pinned.id));
        assert!(visible.contains(&(waku_client::DaemonKey::Local, live[5].1)));
        assert!(visible.contains(&(waku_client::DaemonKey::Local, unread_overflow.id)));
        assert!(!visible.contains(&(waku_client::DaemonKey::Local, read_overflow.id)));
        assert_eq!(fold, Some(SidebarFold::More));

        // Once every live row shows, the fold flips to the swept tail.
        let (all_live, fold) = visible_deliverable_rows(
            &live,
            &dormant,
            &states,
            SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH,
            0,
        );
        assert_eq!(all_live, live);
        assert_eq!(fold, Some(SidebarFold::Dormant));

        let (all_rows, fold) = visible_deliverable_rows(
            &live,
            &dormant,
            &states,
            SIDEBAR_DELIVERABLE_DEFAULT_VISIBLE,
            SIDEBAR_PROJECT_REVEAL_BATCH,
            SIDEBAR_PROJECT_REVEAL_BATCH,
        );
        assert_eq!(all_rows, [live.as_slice(), dormant.as_slice()].concat());
        assert_eq!(fold, None);
    }

    #[test]
    fn sidebar_recency_uses_last_reply_with_creation_fallback() {
        let project_id = Uuid::new_v4();
        let mut renamed_old_session = AgentSession::new(project_id, ProviderKind::Codex);
        renamed_old_session.created_at = 10;
        renamed_old_session.last_reply_at = Some(20);
        renamed_old_session.updated_at = 1_000;

        let mut newer_unanswered_session = AgentSession::new(project_id, ProviderKind::Codex);
        newer_unanswered_session.created_at = 15;
        newer_unanswered_session.last_reply_at = None;
        newer_unanswered_session.updated_at = 15;

        assert_eq!(sidebar_session_timestamp(&renamed_old_session), 20);
        assert_eq!(sidebar_session_timestamp(&newer_unanswered_session), 15);

        let mut sessions = vec![&renamed_old_session, &newer_unanswered_session];
        sort_sidebar_sessions(&mut sessions, SidebarOrdering::LastUpdated);
        assert_eq!(sessions[0].id, renamed_old_session.id);

        sort_sidebar_sessions(&mut sessions, SidebarOrdering::LastCreated);
        assert_eq!(sessions[0].id, newer_unanswered_session.id);
    }

    #[test]
    fn date_groups_follow_last_updated_under_last_created_ordering() {
        use chrono::TimeZone;

        let today = NaiveDate::from_ymd_opt(2026, 8, 12).unwrap();
        let local_epoch = |date: NaiveDate, hour: u32| -> u64 {
            Local
                .from_local_datetime(&date.and_hms_opt(hour, 0, 0).unwrap())
                .earliest()
                .unwrap()
                .timestamp() as u64
        };
        let yesterday = today.pred_opt().unwrap();

        let project_id = Uuid::new_v4();
        let mut replied_today = AgentSession::new(project_id, ProviderKind::Codex);
        replied_today.created_at = local_epoch(yesterday, 12);
        replied_today.last_reply_at = Some(local_epoch(today, 15));

        let mut newcomer = AgentSession::new(project_id, ProviderKind::Codex);
        newcomer.created_at = local_epoch(today, 14);
        newcomer.last_reply_at = None;

        let mut quiet_yesterday = AgentSession::new(project_id, ProviderKind::Codex);
        quiet_yesterday.created_at = local_epoch(yesterday, 11);
        quiet_yesterday.last_reply_at = None;

        let mut sessions = vec![&replied_today, &newcomer, &quiet_yesterday];
        sort_sidebar_sessions(&mut sessions, SidebarOrdering::LastCreated);

        let dates = SidebarDateContext::new(
            Local
                .from_local_datetime(&today.and_hms_opt(16, 0, 0).unwrap())
                .earliest()
                .unwrap(),
            4,
        );
        let groups = date_sidebar_groups(&sessions, dates, &HashMap::new());
        assert_eq!(
            groups[SessionDateGroup::Today.index()],
            vec![newcomer.id, replied_today.id]
        );
        assert_eq!(
            groups[SessionDateGroup::Yesterday.index()],
            vec![quiet_yesterday.id]
        );
    }

    #[test]
    fn date_groups_keep_running_tasks_in_today_across_day_boundary() {
        let boundary = Local
            .with_ymd_and_hms(2026, 8, 12, 4, 0, 0)
            .earliest()
            .unwrap();
        let before_boundary = boundary - chrono::Duration::minutes(1);
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.created_at = before_boundary.timestamp() as u64;
        session.last_reply_at = Some(session.created_at);
        session.status = SessionStatus::Working;

        let before = date_sidebar_groups(
            &[&session],
            SidebarDateContext::new(before_boundary, 4),
            &HashMap::new(),
        );
        let dates = SidebarDateContext::new(boundary, 4);
        let after = date_sidebar_groups(&[&session], dates, &HashMap::new());
        assert_eq!(before[SessionDateGroup::Today.index()], vec![session.id]);
        assert_eq!(after[SessionDateGroup::Today.index()], vec![session.id]);
        assert!(after[SessionDateGroup::Yesterday.index()].is_empty());

        session.status = SessionStatus::Idle;
        let settled = date_sidebar_groups(&[&session], dates, &HashMap::new());
        assert!(settled[SessionDateGroup::Today.index()].is_empty());
        assert_eq!(
            settled[SessionDateGroup::Yesterday.index()],
            vec![session.id]
        );
    }

    #[test]
    fn sidebar_related_tasks_follow_the_newest_member_and_keep_their_own_order() {
        let now = Local.with_ymd_and_hms(2026, 8, 12, 16, 0, 0).unwrap();
        let dates = SidebarDateContext::new(now, 4);
        let now = now.timestamp() as u64;
        let project = Uuid::new_v4();
        let mut parent = AgentSession::new(project, ProviderKind::Codex);
        parent.created_at = now - 3 * 86_400;
        let mut child = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        child.spawn_group_root = Some(parent.id);
        child.created_at = now - 2 * 86_400;
        let mut grandchild = AgentSession::new(project, ProviderKind::Codex);
        grandchild.spawn_group_root = Some(parent.id);
        grandchild.created_at = now - 120;
        let mut standalone = AgentSession::new(project, ProviderKind::Codex);
        standalone.created_at = now - 60;

        let mut sessions = [parent, child, grandchild, standalone];
        let [parent, child, grandchild, standalone] = sessions.each_ref().map(|task| task.id);
        let roots = HashMap::from([(child, parent), (grandchild, parent)]);
        let today = |sessions: &[AgentSession], ordering| {
            let mut sorted = sessions.iter().collect();
            sort_sidebar_sessions(&mut sorted, ordering);
            let [today, ..] = date_sidebar_groups(&sorted, dates, &roots);
            today
        };
        assert_eq!(
            today(&sessions, SidebarOrdering::LastUpdated),
            [standalone, grandchild, child, parent],
        );

        sessions[1].last_reply_at = Some(now);
        let updated = today(&sessions, SidebarOrdering::LastUpdated);
        assert_eq!(updated, [child, grandchild, parent, standalone]);
        assert_eq!(
            today(&sessions, SidebarOrdering::LastCreated),
            [standalone, grandchild, child, parent],
        );

        let rows: Vec<_> = updated.into_iter().map(SidebarRow::Session).collect();
        assert_eq!(
            sidebar_task_group_connections(&rows, 0, child, &roots),
            (false, true)
        );
        assert_eq!(
            sidebar_task_group_connections(&rows, 1, grandchild, &roots),
            (true, true)
        );
        assert_eq!(
            sidebar_task_group_connections(&rows, 2, parent, &roots),
            (true, false)
        );
        assert_eq!(
            sidebar_task_group_connections(&rows, 3, standalone, &roots),
            (false, false)
        );
    }

    #[test]
    fn project_grouping_preserves_global_group_and_session_order() {
        let first_project = Uuid::from_u128(1);
        let second_project = Uuid::from_u128(2);
        let first = AgentSession::new(first_project, ProviderKind::Codex);
        let second = AgentSession::new(second_project, ProviderKind::Codex);
        let third = AgentSession::new(first_project, ProviderKind::Codex);

        let groups =
            project_sidebar_groups(&[&second, &first, &third], &HashSet::new(), &HashSet::new());

        assert_eq!(
            groups,
            vec![
                (SidebarGroup::Project(second_project), vec![second.id]),
                (
                    SidebarGroup::Project(first_project),
                    vec![first.id, third.id]
                ),
            ]
        );
    }

    #[test]
    fn starred_projects_lead_the_group_order() {
        let starred_project = Uuid::from_u128(1);
        let ordinary_project = Uuid::from_u128(2);
        let late_starred_project = Uuid::from_u128(3);
        let ordinary = AgentSession::new(ordinary_project, ProviderKind::Codex);
        let starred = AgentSession::new(starred_project, ProviderKind::Codex);
        let late_starred = AgentSession::new(late_starred_project, ProviderKind::Codex);

        // First-seen order keeps describing recency inside each half: both
        // starred groups lead in their original order, the unstarred group
        // trails.
        let groups = project_sidebar_groups(
            &[&ordinary, &starred, &late_starred],
            &HashSet::new(),
            &HashSet::from([starred_project, late_starred_project]),
        );

        assert_eq!(
            groups,
            vec![
                (SidebarGroup::Project(starred_project), vec![starred.id]),
                (
                    SidebarGroup::Project(late_starred_project),
                    vec![late_starred.id]
                ),
                (SidebarGroup::Project(ordinary_project), vec![ordinary.id]),
            ]
        );
    }

    #[test]
    fn projectless_sessions_share_one_trailing_group() {
        let ordinary_project = Uuid::from_u128(1);
        let first_projectless_project = Uuid::from_u128(2);
        let second_projectless_project = Uuid::from_u128(3);
        let first_projectless = AgentSession::new(first_projectless_project, ProviderKind::Codex);
        let ordinary = AgentSession::new(ordinary_project, ProviderKind::Codex);
        let second_projectless = AgentSession::new(second_projectless_project, ProviderKind::Codex);

        let groups = project_sidebar_groups(
            &[&first_projectless, &ordinary, &second_projectless],
            &HashSet::from([first_projectless_project, second_projectless_project]),
            &HashSet::new(),
        );

        assert_eq!(
            groups,
            vec![
                (SidebarGroup::Project(ordinary_project), vec![ordinary.id]),
                (
                    SidebarGroup::Projectless,
                    vec![first_projectless.id, second_projectless.id]
                ),
            ]
        );
    }

    #[test]
    fn projectless_sidebar_projects_are_paths_under_the_workspace_root() {
        let root = Path::new("/tmp/.goddard/projects");
        let projectless = Project {
            id: Uuid::from_u128(1),
            name: "Task".to_owned(),
            path: root.join("2026-08-23/task"),
            bookmark: None,
            created_at: 0,
            temporary: false,
            starred: false,
            submissions_enabled: false,
            qa_branch: None,
            friend_peer_id: None,
            kind: None,
            resolved_name: None,
        };
        let ordinary = Project {
            id: Uuid::from_u128(2),
            name: "Ordinary".to_owned(),
            path: PathBuf::from("/tmp/dev/ordinary"),
            bookmark: None,
            created_at: 0,
            temporary: false,
            starred: false,
            submissions_enabled: false,
            qa_branch: None,
            friend_peer_id: None,
            kind: None,
            resolved_name: None,
        };

        assert!(sidebar_project_is_projectless(&projectless, Some(root)));
        assert!(!sidebar_project_is_projectless(&ordinary, Some(root)));
        assert!(!sidebar_project_is_projectless(&projectless, None));
    }

    #[test]
    fn persisted_worktree_branches_supply_sidebar_labels() {
        let local = SessionWorkspace::Local;
        let planned = SessionWorkspace::NewWorktree {
            base_branch: Some("develop".to_owned()),
        };
        let worktree = SessionWorkspace::Worktree {
            path: PathBuf::from("/tmp/worktree"),
            name: "my-worktree".to_owned(),
            branch: Some("feature/sidebar".to_owned()),
            base_branch: None,
            adopted_by: None,
            borrowed: false,
        };

        assert_eq!(persisted_sidebar_branch_label(&local), None);
        assert_eq!(persisted_sidebar_branch_label(&planned), Some("develop"));
        assert_eq!(
            persisted_sidebar_branch_label(&worktree),
            Some("my-worktree")
        );
    }

    #[test]
    fn pull_request_badge_reports_aggregate_state_and_oldest_in_class() {
        use waku_client::PullRequestState;

        fn entry(
            number: u64,
            state: PullRequestState,
            is_draft: bool,
            created_at: Option<u64>,
        ) -> waku_client::PullRequestSummary {
            waku_client::PullRequestSummary {
                number,
                title: format!("title {number}"),
                url: format!("https://github.com/o/r/pull/{number}"),
                state,
                is_draft,
                base_branch: "main".to_owned(),
                created_at,
                updated_at: None,
                review_decision: None,
                check_status: None,
                additions: None,
                deletions: None,
                author: None,
                head_branch: None,
            }
        }

        let window = (100, Some(200));
        let open = |number| entry(number, PullRequestState::Open, false, Some(150));

        assert!(sidebar_pull_request_badge(&[], window).is_none());

        let badge = sidebar_pull_request_badge(&[open(7)], window).unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Open);
        assert_eq!(badge.number, 7);
        assert_eq!(badge.others, 0);

        // Any open wins the aggregate; the badge number comes from the open
        // class, not the lowest number overall.
        let badge = sidebar_pull_request_badge(
            &[
                entry(3, PullRequestState::Merged, false, Some(150)),
                open(9),
                open(5),
            ],
            window,
        )
        .unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Open);
        assert_eq!(badge.number, 5);
        assert_eq!(badge.others, 2);

        // Draft only when every entry is one.
        let badge = sidebar_pull_request_badge(
            &[
                entry(4, PullRequestState::Open, true, Some(150)),
                entry(6, PullRequestState::Open, true, Some(150)),
            ],
            window,
        )
        .unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Draft);
        assert_eq!(badge.number, 4);

        let badge = sidebar_pull_request_badge(
            &[
                entry(4, PullRequestState::Open, true, Some(150)),
                entry(6, PullRequestState::Closed, false, Some(150)),
            ],
            window,
        )
        .unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Open);
        assert_eq!(badge.number, 4);

        let badge = sidebar_pull_request_badge(
            &[
                entry(8, PullRequestState::Merged, false, Some(150)),
                entry(2, PullRequestState::Merged, false, Some(150)),
            ],
            window,
        )
        .unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Merged);
        assert_eq!(badge.number, 2);

        let badge = sidebar_pull_request_badge(
            &[
                entry(8, PullRequestState::Merged, false, Some(150)),
                entry(2, PullRequestState::Closed, false, Some(150)),
            ],
            window,
        )
        .unwrap();
        assert_eq!(badge.state, SidebarPullRequestState::Closed);
        assert_eq!(badge.number, 2);
    }

    #[test]
    fn pull_request_badge_only_counts_pull_requests_inside_the_session_window() {
        use waku_client::PullRequestState;

        fn entry(number: u64, created_at: Option<u64>) -> waku_client::PullRequestSummary {
            waku_client::PullRequestSummary {
                number,
                title: format!("title {number}"),
                url: format!("https://github.com/o/r/pull/{number}"),
                state: PullRequestState::Open,
                is_draft: false,
                base_branch: "main".to_owned(),
                created_at,
                updated_at: None,
                review_decision: None,
                check_status: None,
                additions: None,
                deletions: None,
                author: None,
                head_branch: None,
            }
        }

        // Before the first turn and after the last turn ended are somebody
        // else's pull requests even though they share the branch.
        let badge = sidebar_pull_request_badge(
            &[entry(3, Some(50)), entry(9, Some(500))],
            (100, Some(200)),
        );
        assert!(badge.is_none());

        let badge = sidebar_pull_request_badge(
            &[entry(3, Some(50)), entry(9, Some(150)), entry(4, Some(500))],
            (100, Some(200)),
        )
        .unwrap();
        assert_eq!(badge.number, 9);
        assert_eq!(badge.others, 0);

        // An in-flight turn leaves the window open, and a host that reports
        // no creation time is kept rather than dropped.
        let badge = sidebar_pull_request_badge(&[entry(9, Some(500)), entry(4, None)], (100, None))
            .unwrap();
        assert_eq!(badge.number, 4);
        assert_eq!(badge.others, 1);
    }

    #[test]
    fn sidebar_multi_selection_range_includes_selected_deliverable_and_both_endpoints() {
        let task = Uuid::new_v4();
        let key = waku_client::DaemonKey::Local;
        let first_id = Uuid::new_v4();
        let last_id = Uuid::new_v4();
        let first = SidebarSelection::Deliverable(key, first_id);
        let last = SidebarSelection::Deliverable(key, last_id);
        let rows = [
            SidebarRow::Session(task),
            SidebarRow::Deliverable(key, first_id),
            SidebarRow::Session(Uuid::new_v4()),
            SidebarRow::Deliverable(key, last_id),
        ];
        for (selected, clicked) in [(first, last), (last, first)] {
            let range =
                sidebar_multi_selection_range(&rows, None, Some(selected), Some(task), clicked)
                    .unwrap();
            let members: Vec<_> = range.iter().filter_map(sidebar_row_selection).collect();
            assert_eq!(
                members,
                rows[1..]
                    .iter()
                    .filter_map(sidebar_row_selection)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn sidebar_multi_selection_range_uses_task_selection_or_existing_anchor() {
        let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let rows = ids.map(SidebarRow::Session);
        let clicked = SidebarSelection::Session(ids[2]);
        let initial =
            sidebar_multi_selection_range(&rows, None, None, Some(ids[0]), clicked).unwrap();
        assert_eq!(initial.len(), 3);
        let extended = sidebar_multi_selection_range(
            &rows,
            Some(SidebarSelection::Session(ids[1])),
            None,
            Some(ids[0]),
            clicked,
        )
        .unwrap();
        assert_eq!(extended.len(), 2);
    }

    #[test]
    fn pending_session_replaces_sidebar_selection_immediately() {
        let current = Uuid::from_u128(1);
        let pending = Uuid::from_u128(2);

        assert!(!sidebar_session_selected(
            Some(current),
            Some(pending),
            current
        ));
        assert!(sidebar_session_selected(
            Some(current),
            Some(pending),
            pending
        ));
        assert!(sidebar_session_selected(Some(current), None, current));
    }

    #[test]
    fn archive_row_updates_preserve_the_viewport_anchor() {
        let rows: Vec<_> = (1..=40)
            .map(|id| SidebarRow::Session(Uuid::from_u128(id)))
            .collect();
        let list = ListState::new(rows.len(), ListAlignment::Top, px(0.0));
        list.scroll_to(ListOffset {
            item_ix: 20,
            offset_in_item: px(7.0),
        });

        // Archive above the viewport and change another row below it. The
        // changed range spans the anchor, as happens when date groups change.
        let mut updated = rows.clone();
        updated.remove(5);
        updated[30] = SidebarRow::Session(Uuid::from_u128(100));
        splice_sidebar_rows(14., &list, &rows, &updated);
        let top = list.logical_scroll_top();
        assert_eq!(updated[top.item_ix], rows[20]);
        assert_eq!(top.offset_in_item, px(7.0));

        // Archiving the top row keeps its successor in the same slot.
        let mut archived_top = updated.clone();
        archived_top.remove(top.item_ix);
        splice_sidebar_rows(14., &list, &updated, &archived_top);
        assert_eq!(list.logical_scroll_top().item_ix, top.item_ix);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(7.0));
    }

    #[test]
    fn sidebar_reveal_scrolls_only_when_the_destination_is_clipped() {
        let rows: Vec<_> = (1..=40)
            .map(|id| SidebarRow::Session(Uuid::from_u128(id)))
            .collect();
        let top = ListOffset {
            item_ix: 20,
            offset_in_item: px(7.0),
        };
        let row_height = |row| sidebar_row_height(row, 14.);
        let height = row_height(rows[20]);
        // This also holds immediately after splicing, before rows are measured.
        assert!(sidebar_reveal_offset(row_height, &rows, 21, top, height * 4.0).is_none());
        let above = sidebar_reveal_offset(row_height, &rows, 20, top, height * 4.0).unwrap();
        assert_eq!(above.item_ix, 20);
        assert_eq!(above.offset_in_item, px(0.0));
        let below = sidebar_reveal_offset(row_height, &rows, 24, top, height * 4.0).unwrap();
        assert_eq!(below.item_ix, 21);
        assert_eq!(below.offset_in_item, px(0.0));
    }

    #[test]
    fn group_local_option_maps_rows_to_their_owning_header() {
        let key = waku_client::DaemonKey::Local;
        let rows = vec![
            SidebarRow::Search,
            SidebarRow::Boss(key),
            SidebarRow::Header(SidebarGroup::Outcomes),
            SidebarRow::Employee(Uuid::from_u128(1)),
            SidebarRow::Header(SidebarGroup::Errands),
            SidebarRow::Employee(Uuid::from_u128(2)),
            SidebarRow::CollapsibleGroupSpacer { collapsed: false },
            SidebarRow::Header(SidebarGroup::Date(SessionDateGroup::Today)),
            SidebarRow::Session(Uuid::from_u128(3)),
            SidebarRow::ShowMore(SidebarGroup::Date(SessionDateGroup::Today)),
        ];
        // Chrome rows and the boss row belong to no group.
        assert_eq!(sidebar_row_group_header(&rows, 0), None);
        assert_eq!(sidebar_row_group_header(&rows, 1), None);
        // A header owns itself; member and fold rows own their header — the
        // second boss section does not inherit the first's header.
        assert_eq!(sidebar_row_group_header(&rows, 2), Some(2));
        assert_eq!(sidebar_row_group_header(&rows, 3), Some(2));
        assert_eq!(sidebar_row_group_header(&rows, 4), Some(4));
        assert_eq!(sidebar_row_group_header(&rows, 5), Some(4));
        assert_eq!(sidebar_row_group_header(&rows, 6), Some(4));
        assert_eq!(sidebar_row_group_header(&rows, 7), Some(7));
        assert_eq!(sidebar_row_group_header(&rows, 8), Some(7));
        assert_eq!(sidebar_row_group_header(&rows, 9), Some(7));

        // The engagement validates against the snapshot: only the armed
        // header's own index and group pass, so a rebuild that shifts rows
        // drops it rather than letting it drift onto a neighbor.
        let engaged = SidebarGroupAlt {
            row: 7,
            group: SidebarGroup::Date(SessionDateGroup::Today),
            boss: None,
            sticky: false,
        };
        assert!(sidebar_group_alt_active(&rows, engaged));
        assert!(!sidebar_group_alt_active(
            &rows,
            SidebarGroupAlt { row: 2, ..engaged }
        ));
        assert!(!sidebar_group_alt_active(
            &rows,
            SidebarGroupAlt {
                row: 7,
                group: SidebarGroup::Date(SessionDateGroup::Yesterday),
                ..engaged
            }
        ));
        let shifted = [&rows[..7], &rows[7..]].concat();
        let mut shifted = shifted;
        shifted.insert(0, SidebarRow::Inbox);
        assert!(!sidebar_group_alt_active(&shifted, engaged));
    }

    #[test]
    fn repeated_group_headers_get_distinct_occurrences() {
        // Two boss blocks repeat the same employee-section headers; each
        // header's occurrence — not just its group — names its focus handle
        // and hover group, so controls never leak across sections.
        let rows = vec![
            SidebarRow::Search,
            SidebarRow::Boss(waku_client::DaemonKey::Local),
            SidebarRow::Header(SidebarGroup::Employees),
            SidebarRow::Employee(Uuid::from_u128(1)),
            SidebarRow::Boss(waku_client::DaemonKey::Remote(Uuid::from_u128(9))),
            SidebarRow::Header(SidebarGroup::Employees),
            SidebarRow::Employee(Uuid::from_u128(2)),
            SidebarRow::Header(SidebarGroup::Employees),
            SidebarRow::Employee(Uuid::from_u128(3)),
            SidebarRow::Header(SidebarGroup::Date(SessionDateGroup::Today)),
        ];
        assert_eq!(sidebar_group_header_occurrence(&rows, 2), 0);
        assert_eq!(sidebar_group_header_occurrence(&rows, 5), 1);
        assert_eq!(sidebar_group_header_occurrence(&rows, 7), 2);
        // Singleton groups always land on zero; non-header rows do too.
        assert_eq!(sidebar_group_header_occurrence(&rows, 9), 0);
        assert_eq!(sidebar_group_header_occurrence(&rows, 6), 0);
        assert_eq!(sidebar_group_header_occurrence(&rows, 0), 0);
    }

    #[test]
    fn group_local_option_date_label_marks_only_previous_years() {
        let now = Local
            .with_ymd_and_hms(2026, 11, 7, 15, 0, 0)
            .earliest()
            .unwrap()
            .timestamp() as u64;
        let this_year = Local
            .with_ymd_and_hms(2026, 10, 25, 9, 0, 0)
            .earliest()
            .unwrap()
            .timestamp() as u64;
        assert_eq!(sidebar_short_date(this_year, now), "Oct 25");
        let last_year = Local
            .with_ymd_and_hms(2025, 10, 25, 9, 0, 0)
            .earliest()
            .unwrap()
            .timestamp() as u64;
        assert_eq!(sidebar_short_date(last_year, now), "Oct 25, 2025");
        // The year boundary compares calendar years, not elapsed time — a
        // December reply stays current-year on January first.
        let new_year = Local
            .with_ymd_and_hms(2027, 1, 1, 0, 30, 0)
            .earliest()
            .unwrap()
            .timestamp() as u64;
        let december = Local
            .with_ymd_and_hms(2026, 12, 31, 23, 0, 0)
            .earliest()
            .unwrap()
            .timestamp() as u64;
        assert_eq!(sidebar_short_date(december, new_year), "Dec 31, 2026");
    }

    #[test]
    fn sidebar_layout_measures_mixed_groups_and_larger_type() {
        use SidebarGroup::{Date, Deliverables, Outcomes, Terminals};
        use SidebarRow::*;
        let key = waku_client::DaemonKey::Local;
        let id = Uuid::from_u128(1);
        let height = |row| sidebar_row_height(row, 14.);
        for row in [Search, Projects, Inbox, Header(Terminals)] {
            assert_eq!(height(row), px(32.));
        }
        assert_eq!(height(Header(Deliverables)), px(34.));
        assert_eq!(height(Header(Date(SessionDateGroup::Today))), px(28.));
        assert_eq!(height(Deliverable(key, id)) + height(GroupSpacer), px(60.));
        assert_eq!(height(Boss(key)), px(42.));
        assert_eq!(height(Counsel(key)), px(42.));
        let mut rows = Vec::new();
        append_sidebar_planning_group(&mut rows, &[id], false);
        append_sidebar_employee_group(&mut rows, Outcomes, key, &[id], &[], false, 0);
        assert_eq!(rows.into_iter().map(height).sum::<Pixels>(), px(157.));
        for row in [
            Session(id),
            Terminal(id),
            Deliverable(key, id),
            Employee(id),
            Planning(id),
        ] {
            assert_eq!(height(row), px(49.));
            assert_eq!(
                sidebar_row_height(row, 18.),
                px(NavigationRow::STANDARD.step(18.))
            );
        }
    }

    #[test]
    fn sidebar_reveal_uses_nearest_bottom_edge_for_an_unmeasured_lower_row() {
        let target = Uuid::from_u128(31);
        let group = SidebarGroup::Date(SessionDateGroup::Today);
        let mut rows = vec![SidebarRow::Search, SidebarRow::Header(group)];
        rows.extend((1..=40).map(|id| SidebarRow::Session(Uuid::from_u128(id))));
        rows.push(SidebarRow::GroupSpacer);

        let index = sidebar_session_row_index(&rows, target).unwrap();
        let offset = sidebar_bottom_aligned_offset(
            |row| sidebar_row_height(row, 14.),
            &rows,
            index,
            px(400.0),
        );

        assert_eq!(index, 32);
        assert_eq!(offset.item_ix, 24);
        assert_eq!(offset.offset_in_item, px(41.0));
        let visible_height = rows[offset.item_ix..=index]
            .iter()
            .copied()
            .map(|row| sidebar_row_height(row, 14.))
            .fold(Pixels::ZERO, |height, row| height + row)
            - offset.offset_in_item;
        assert_eq!(visible_height, px(400.0));
        assert_eq!(sidebar_session_row_index(&rows, Uuid::from_u128(41)), None);
    }

    /// Mirrors production's topology: the root owns the row's state and
    /// notifies itself, the sidebar pane is a `.cached` sibling entity that
    /// fans root notifies out through `cx.observe` like `WakuPane::bind`.
    struct RenameRootHarness {
        sidebar: Entity<RenameSidebarHarness>,
        composer_focus: FocusHandle,
        renaming: bool,
        title: SharedString,
        input: Entity<TextInput>,
        menu: ContextMenuHandle,
        list: ListState,
    }

    struct RenameSidebarHarness {
        waku: Option<WeakEntity<RenameRootHarness>>,
    }

    impl RenameSidebarHarness {
        fn bind(waku: &Entity<RenameRootHarness>, cx: &mut Context<Self>) -> Self {
            cx.observe(waku, |_, waku, cx| {
                let _ = waku.read(cx);
                cx.notify();
            })
            .detach();
            Self {
                waku: Some(waku.downgrade()),
            }
        }
    }

    impl Render for RenameRootHarness {
        fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                self.sidebar
                    .clone()
                    .cached(StyleRefinement::default().w(px(220.0)).h_full().flex_none()),
            )
        }
    }

    impl Render for RenameSidebarHarness {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let waku = self.waku.clone().and_then(|waku| waku.upgrade());
            div().size_full().flex().flex_col().child(
                list(
                    waku.as_ref()
                        .map(|waku| waku.read(cx).list.clone())
                        .unwrap_or_else(|| ListState::new(0, ListAlignment::Top, px(0.0))),
                    move |_ix, _window, cx| {
                        waku.as_ref()
                            .map(|waku| waku.update(cx, |this, cx| this.row(cx)))
                            .unwrap_or_else(|| div().into_any_element())
                    },
                )
                .flex_1()
                .min_h_0(),
            )
        }
    }

    impl RenameRootHarness {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let input = cx.new(|cx| TextInput::new(window, cx));
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Submit(_) = event {
                    this.renaming = false;
                    this.title = input.read(cx).content().trim().to_owned().into();
                    cx.notify();
                }
            })
            .detach();
            let composer_focus = cx.focus_handle();
            cx.on_focus_lost(window, |this, window, cx| {
                let focus = this.composer_focus.clone();
                window.focus(&focus, cx);
            })
            .detach();
            let waku = cx.entity();
            Self {
                sidebar: cx.new(|cx| RenameSidebarHarness::bind(&waku, cx)),
                composer_focus,
                renaming: false,
                title: "A quite long session title that still fits the row".into(),
                input,
                menu: ContextMenuHandle::new(cx),
                list: ListState::new(1, ListAlignment::Top, px(100.0)),
            }
        }

        fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.renaming = true;
            let title = self.title.clone();
            self.input.update(cx, |input, cx| {
                input.set_content(title, cx);
                input.select_all_text(cx);
            });
            let focus = self.input.read(cx).focus();
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            cx.notify();
        }

        fn row(&mut self, cx: &mut Context<Self>) -> AnyElement {
            let title = if self.renaming {
                div()
                    .id("session-rename-field")
                    .h(px(18.0))
                    .flex_1()
                    .min_w_0()
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .text_size(sp(13.5))
                    .mr(px(14.0))
                    .child(self.input.clone())
                    .into_any_element()
            } else {
                div()
                    .debug_selector(|| "session-title".into())
                    .id("session-title")
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .line_clamp(1)
                    .text_overflow(gpui::TextOverflow::Truncate("...".into()))
                    .text_size(sp(13.5))
                    .on_click(|_, _, _| {})
                    .mr(px(14.0))
                    .child(self.title.clone())
                    .into_any_element()
            };
            let renaming = self.renaming;
            let row = div()
                .id("session-row")
                .w_full()
                .min_w_0()
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .child(
                    div()
                        .group("session-row")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .debug_selector(|| "title-row".into())
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .overflow_hidden()
                                .line_height(sp(18.0))
                                .relative()
                                .child(title)
                                .child(
                                    div()
                                        .id("session-pin")
                                        .flex_none()
                                        .w_0()
                                        .h(px(18.0))
                                        .overflow_hidden()
                                        .opacity(0.0)
                                        .group_hover("session-row", |style| {
                                            style.w(px(20.0)).opacity(1.0)
                                        }),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "session-archive".into())
                                        .id("session-archive")
                                        .flex_none()
                                        .w_0()
                                        .h(px(18.0))
                                        .overflow_hidden()
                                        .opacity(0.0)
                                        .group_hover("session-row", |style| {
                                            style.w(px(20.0)).opacity(1.0)
                                        }),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "status-indicator".into())
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right_0()
                                        .flex_none()
                                        .w(px(20.0))
                                        .h(px(18.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .group_hover("session-row", |style| style.invisible())
                                        .child(div().size(px(7.0)).rounded_full()),
                                ),
                        ),
                );
            if renaming {
                div().w_full().child(row).into_any_element()
            } else {
                let entity = cx.entity().downgrade();
                context_menu(
                    div().w_full().child(row),
                    "session-menu",
                    &self.menu,
                    move |_| {
                        let entity = entity.clone();
                        vec![
                            MenuItem::custom(|_, _| {
                                div()
                                    .debug_selector(|| "rename-item".into())
                                    .child("Rename")
                                    .into_any_element()
                            })
                            .on_click(move |window, cx| {
                                let _ = entity.update(cx, |this, cx| this.begin_rename(window, cx));
                            }),
                        ]
                    },
                )
                .into_any_element()
            }
        }
    }

    #[gpui::test]
    fn renamed_row_status_indicator_stays_right_aligned(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| RenameRootHarness::new(window, cx));
        // The field's Enter→Submit binding lives in the app-level keymap.
        cx.update(|_window, cx| crate::input::init(cx));
        cx.run_until_parked();
        let before = cx
            .debug_bounds("status-indicator")
            .expect("status indicator should paint");

        cx.simulate_mouse_move(before.center(), None, Modifiers::none());
        cx.run_until_parked();
        let status_slot = cx
            .debug_bounds("status-indicator")
            .expect("status slot should remain laid out while hovered");
        let archive = cx
            .debug_bounds("session-archive")
            .expect("archive button should paint on hover");
        assert_eq!(status_slot.size.width, px(20.0));
        assert_eq!(archive.size.width, px(20.0));
        assert_eq!(status_slot.center().x, archive.center().x);
        cx.simulate_mouse_move(point(px(400.0), px(300.0)), None, Modifiers::none());
        cx.run_until_parked();

        // Right-click the row, release in place, then activate Rename from
        // the card — the same path the context menu takes in production.
        let over_row = before.center();
        cx.simulate_mouse_down(over_row, gpui::MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(over_row, gpui::MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.read(|app| view.read(app).menu.is_open()),
            "right-click should open the context menu"
        );
        let item = cx
            .debug_bounds("rename-item")
            .expect("the rename item should paint");
        cx.simulate_mouse_down(item.center(), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(item.center(), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();

        let renaming = cx.read(|app| view.read(app).renaming);
        assert!(renaming, "Rename menu item should open the inline field");
        // The input's focus lands via `on_next_frame`, which tests must
        // deliver explicitly — `run_until_parked` alone doesn't run it.
        cx.update(|window, cx| window.simulate_next_frame(cx));

        cx.simulate_input("Short");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // Move the pointer off the row so group-hover reveals the indicator.
        cx.simulate_mouse_move(point(px(400.0), px(300.0)), None, Modifiers::none());
        cx.run_until_parked();

        let after = cx
            .debug_bounds("status-indicator")
            .expect("status indicator should paint");
        let row = cx
            .debug_bounds("title-row")
            .expect("title row should paint");
        let title = cx
            .debug_bounds("session-title")
            .expect("title should paint");
        assert_eq!(after.origin.x, before.origin.x);
        assert_eq!(after.right(), row.right());
        // The title keeps its margin against the overlayed indicator.
        assert_eq!(after.origin.x - title.right(), px(6.0));
    }
}
