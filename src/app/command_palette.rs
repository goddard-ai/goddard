//! The window-wide command palette opened with the platform's primary shortcut + K.
//!
//! The search field keeps real focus while the list cursor is drawn, matching
//! native pickers and Zed's command palette. Metadata results rebuild when the
//! query changes. A debounced background SQLite scan supplies transcript matches
//! when task titles do not match. Caret blinks repaint the in-memory snapshot.

use std::cmp::Reverse;

use gpui::{Action, KeyBinding, StyledText, TextRun, actions};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use waku_protocol::workspace::{GitHubAvailability, GitHubRepoRef, RepoWorktree};

use super::*;

mod merge_submit_backup;
mod worktree_search;
use crate::git_branch::BranchUpstreamSnapshot;
use crate::ui::shortcut::ShortcutHint;
use crate::ui::style::{DesktopStyle, NavigationRow, TextRole};
use worktree_search::WorktreeSearch;

actions!(
    waku_command_palette,
    [
        SelectNext,
        SelectPrevious,
        SelectFirst,
        SelectLast,
        SelectPageDown,
        SelectPageUp,
        Confirm,
        SearchHistory,
        ConfirmKeepOpen,
        Dismiss
    ]
);

const SEARCH_CONTEXT: &str = "CommandPalette > TextInput";
const MAX_TASK_RESULTS: usize = 12;
const MAX_UNARCHIVE_RESULTS: usize = 20;
const MIN_LITERAL_PALETTE_SUBSTRING_CHARS: usize = 3;
const MAX_RESUME_RESULTS: usize = 30;
const PROVIDER_SESSION_CATALOG_LIMIT: usize = 250;
const MESSAGE_SEARCH_LIMIT: usize = 50;
/// Sources one employee-chat lookup returns — the daemon caps per-source
/// hits anyway, so this bounds the drill-in's list length.
const EMPLOYEE_CHAT_SEARCH_LIMIT: usize = 20;
const MESSAGE_SEARCH_CACHE_CAPACITY: usize = 24;
const PAGE_STEP: isize = 7;
const MESSAGE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(90);
const SEARCH_ROW_HEIGHT: f32 = 60.0;
const SECTION_HEADER_HEIGHT: f32 = 30.0;
const PROVIDER_SECTION_TOP_MARGIN: f32 = 8.0;
const RESULT_ROW_HEIGHT: f32 = 44.0;
const TASK_EXCERPT_HEIGHT: f32 = 20.0;
const CONTENT_RESULT_ROW_HEIGHT: f32 = 60.0;
const EMPTY_RESULTS_HEIGHT: f32 = 180.0;
const RESULTS_BOTTOM_PADDING: f32 = 8.0;
/// How far below each search root the "New task in…" scan descends — deep
/// enough for `~/dev/group/repo`, shallow enough to stay out of dependency
/// and generated trees.
const DIRECTORY_SEARCH_DEPTH: usize = 4;
const DIRECTORY_SEARCH_CAP: usize = 5_000;
const MAX_DIRECTORY_RESULTS: usize = 50;
const FOOTER_HEIGHT: f32 = 30.0;
const MAX_CARD_HEIGHT: f32 = 480.0;
const MAX_TASK_CARD_HEIGHT: f32 = 576.0;
/// ⌘K-then-↵ is muscle memory for clearing terminal scrollback: an Enter
/// this close to opening is the chord's tail, not a selection.
const CONFIRM_OPEN_GRACE: Duration = Duration::from_millis(250);

/// Bind list navigation beneath the focused one-line input. This is registered
/// after the input's bindings, although the more-specific key context would
/// win either way.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, Some(SEARCH_CONTEXT)),
        KeyBinding::new("up", SelectPrevious, Some(SEARCH_CONTEXT)),
        KeyBinding::new("ctrl-n", SelectNext, Some(SEARCH_CONTEXT)),
        KeyBinding::new("ctrl-p", SelectPrevious, Some(SEARCH_CONTEXT)),
        KeyBinding::new("tab", SelectNext, Some(SEARCH_CONTEXT)),
        KeyBinding::new("shift-tab", SelectPrevious, Some(SEARCH_CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(SEARCH_CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(SEARCH_CONTEXT)),
        KeyBinding::new("pagedown", SelectPageDown, Some(SEARCH_CONTEXT)),
        KeyBinding::new("pageup", SelectPageUp, Some(SEARCH_CONTEXT)),
        KeyBinding::new(
            crate::platform::primary_shortcut("cmd-enter", "ctrl-enter"),
            SearchHistory,
            Some(SEARCH_CONTEXT),
        ),
        KeyBinding::new("enter", Confirm, Some(SEARCH_CONTEXT)),
        // The "Sync branch…" project step alone acts on it — everywhere else
        // the chord is a no-op. This context outranks the input's own
        // shift-enter newline binding.
        KeyBinding::new("shift-enter", ConfirmKeepOpen, Some(SEARCH_CONTEXT)),
        // The query field propagates Escape without clearing its contents,
        // so the palette closes on the first press.
        KeyBinding::new("escape", Dismiss, Some("CommandPalette")),
    ]);
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum PaletteSection {
    BestMatch,
    Suggested,
    Tasks,
    Sessions,
    Providers,
    Commands,
    CustomCommands,
    Prompts,
    Settings,
    // Drill-in sections; they never appear in Commands view.
    Projects,
    Scripts,
    // The run-script where-to-run step's listing; never in Commands view.
    Worktrees,
    // The "New task in…" picker's directory listing; never in Commands view.
    Directories,
    Templates,
    // The "Change base branch" picker's branch listing; never in Commands
    // view.
    Branches,
    // The "Search employee chats" drill-in's listing; never in Commands
    // view.
    EmployeeChats,
}

impl PaletteSection {
    fn label(self) -> String {
        crate::i18n::translate(match self {
            Self::BestMatch => "command_palette.best_match",
            Self::Suggested => "command_palette.suggested",
            Self::Tasks => "command_palette.tasks",
            Self::Sessions => "command_palette.sessions",
            Self::Providers => "command_palette.providers",
            Self::Commands => "command_palette.commands",
            Self::CustomCommands => "command_palette.custom_commands",
            Self::Prompts => "command_palette.prompts",
            Self::Settings => "command_palette.settings",
            Self::Projects => "command_palette.projects",
            Self::Scripts => "command_palette.scripts",
            Self::Worktrees => "command_palette.worktrees",
            Self::Directories => "command_palette.directories",
            Self::Templates => "command_palette.templates",
            Self::Branches => "command_palette.branches",
            Self::EmployeeChats => "command_palette.employee_chats",
        })
    }

    fn query_rank(self) -> usize {
        match self {
            Self::BestMatch
            | Self::Commands
            | Self::Suggested
            | Self::Sessions
            | Self::Providers => 0,
            Self::CustomCommands | Self::Prompts => 1,
            Self::Tasks => 2,
            Self::Settings => 3,
            Self::Projects
            | Self::Scripts
            | Self::Worktrees
            | Self::Directories
            | Self::Templates
            | Self::Branches
            | Self::EmployeeChats => 4,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PaletteIcon {
    Asset(&'static str),
    Provider(ProviderKind),
    Employee {
        session_id: Uuid,
        job_title: Option<SharedString>,
    },
    Session {
        provider: ProviderKind,
        project: SharedString,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PaletteIdentifier {
    TaskId,
    AgentCliThreadId,
}

impl PaletteIdentifier {
    const ALL: [Self; 2] = [Self::TaskId, Self::AgentCliThreadId];

    fn value(self, session: Option<&AgentSession>) -> Option<String> {
        let session = session?;
        match self {
            Self::TaskId => Some(session.id.to_string()),
            Self::AgentCliThreadId => session.provider_native_id().map(str::to_owned),
        }
    }

    fn label(self) -> String {
        tr!(match self {
            Self::TaskId => "command_palette.copy_task_id",
            Self::AgentCliThreadId => "command_palette.copy_agent_cli_thread_id",
        })
    }

    fn copied_message(self) -> String {
        tr!(match self {
            Self::TaskId => "command_palette.task_id_copied",
            Self::AgentCliThreadId => "command_palette.agent_cli_thread_id_copied",
        })
    }

    fn keywords(self) -> &'static str {
        match self {
            Self::TaskId => "copy task id uuid identifier session debug",
            Self::AgentCliThreadId => {
                "copy agent cli thread id native session uuid identifier codex claude debug"
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PaletteAction {
    OpenDuo,
    StartQa,
    EditQaSetup,
    ChooseQaProject(Uuid),
    NewTask,
    NewTaskIn,
    /// "New terminal in…" — the project picker; the pick floats a fresh
    /// terminal rooted at the project.
    NewTerminalIn,
    CloseIdleTerminals,
    SplitTerminalRight,
    SplitTerminalDown,
    NavigateTerminal(Uuid, terminals::TerminalCheckoutTarget),
    CopyTerminalScrollback(Uuid),
    NewTaskInDirectory(PathBuf, bool),
    NewTaskProjectless(bool),
    NewTaskInSameWorktree,
    NewIncognitoTask,
    NewIncognitoTaskIn,
    NewIncognitoTaskInSameWorktree,
    Resume,
    ChooseResumeProvider,
    SelectResumeProvider(ProviderKind),
    ResumeProviderSession(waku_client::DaemonKey, ProviderSessionSummary),
    OpenProject,
    GoToProjects,
    GoToInbox,
    GoToAutomations,
    AddRemoteHost,
    OpenRemoveProject,
    RemoveProject(Uuid),
    /// "Focus project…" — opens the project picker drill-in.
    OpenFocusProject,
    ChooseFocusProject(Uuid),
    /// Clears the sidebar's project filter — the command swaps to this
    /// while a project is focused.
    UnfocusProject,
    FocusComposer,
    CreateDraft,
    ViewDrafts,
    HiddenDrafts,
    OpenRecentPrompts,
    RestoreRecentPrompt(usize),
    CopyIdentifier(PaletteIdentifier),
    ChooseModel,
    ToggleWorkspace,
    OpenOnGitHub,
    MoveToWorktree,
    LandChanges,
    ChangeBaseBranch,
    RebaseWorktree {
        workspace: PathBuf,
        base: String,
    },
    RebaseOntoBranch {
        workspace: PathBuf,
        branch: String,
        onto: Option<String>,
    },
    GitHistory(Option<String>),
    CopyBranchName(PathBuf),
    CopyCommitLink(String),
    GitCommit(PathBuf),
    GitPush(PathBuf),
    GitPull(PathBuf),
    GitPullRebase(PathBuf),
    OpenBackup,
    ChooseBackupProject(Uuid),
    ChooseBackupRemote(waku_protocol::landing::MergeSubmitBackupRemote),
    ConfirmBackup(waku_protocol::landing::MergeSubmitBackupTarget),
    RetryBackup(Uuid),
    DisableBackup(Uuid),
    SyncBranch,
    /// The "Sync branch…" fallback picker's pick: open the branch picker
    /// rooted at this project's path.
    ChooseSyncBranchProject(Uuid),
    ChooseCodeBlockProject(Uuid),
    CompactContext,
    ToggleRush(Uuid),
    GenerateVoiceBriefing,
    CancelVoiceBriefing,
    ToggleAutomaticVoiceBriefings,
    ToggleUsage,
    CheckForUpdates,
    CollapseSidebarGroups,
    GoToNextUnreadCompletion,
    WeeklyInsights,
    MarkAllSessionsRead,
    UndoArchive,
    ClearBossTasks,
    OpenUnarchive,
    UnarchiveTask(Uuid),
    ToggleSidebar,
    ToggleRightPanel,
    ToggleBigPicture,
    OpenSettings(SettingsPage),
    FindSetting(SettingsPage, String),
    SearchHistory,
    SelectTask(Uuid),
    RunCustomCommand(Uuid),
    NewCustomCommand,
    InsertPromptTemplate(SlashCommand),
    OpenSavePrompt,
    /// "Search employee chats…" — opens the employee-history drill-in.
    OpenEmployeeChats,
    /// A resolved employee-chat hit: open its record on the matched
    /// passage.
    OpenEmployeeChat {
        task_id: Uuid,
        message_id: Uuid,
    },
    DoubleCheck,
    SavePromptAs(String),
    RevealPromptTemplates,
    InspectElements,
    InspectColors,
    ToggleAutoRestart,
    SearchWorktrees,
    SearchWorktreeProject(Uuid),
    SearchWorktree(PathBuf),
    WorktreeNewTask,
    WorktreeToggleArchived,
    WorktreeChangeProject,
    OpenRunScript,
    OpenCustomScript,
    RunCustomScript(Uuid, String),
    ChooseRunScriptProject(Uuid),
    /// Script picked — advance to the where-to-run step, or run straight
    /// through when it would offer a single location.
    ChooseRunScriptLocation {
        project: Uuid,
        script: run_script::ProjectScript,
    },
    RunScript {
        project: Uuid,
        script: run_script::ProjectScript,
        location: run_script::ScriptRunTarget,
    },
    CreateGitHubIssue,
    ChooseIssueProject(Uuid),
    ChooseIssueTemplate(waku_protocol::workspace::IssueTemplate),
    NewBlankIssue,
    ReclaimSpace,
    AddFriend,
    CopyFriendCode,
    ShareFileOrFolder,
    ShareFileWithFriend(String),
    SyncTo(bool),
    ChooseSyncProject(Uuid, bool),
    SyncToHost(Uuid, Uuid),
    SyncToFriend(Uuid, String),
    ShareProject,
    ChooseShareProject(Uuid),
    ShareProjectWithFriend {
        project: Uuid,
        friend: String,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum CommandPaletteView {
    #[default]
    Commands,
    Resume,
    ResumeProviders,
    WorktreeProjects,
    WorktreeSearch,
    WorktreeTasks,
    RunScriptProjects,
    CustomScript,
    RunScripts,
    /// The run-script flow's where-to-run step: the task's workspace, the
    /// local checkout, and the repo's foreign worktrees.
    RunScriptWorktrees,
    /// The "Remove project…" project picker.
    RemoveProject,
    /// The "Focus project…" project picker.
    FocusProject,
    Unarchive,
    ShareFileFriends,
    SyncProjects(bool),
    SyncTargets(Uuid, bool),
    ShareProjects,
    ShareProjectFriends(Uuid),
    /// The "New task in…" directory picker.
    NewTaskIn,
    IssueProjects,
    BackupProjects,
    BackupRemotes,
    BackupBranch,
    /// The "Sync branch…" fallback's project picker — shown when neither a
    /// session workspace nor a selected project supplied a repository.
    SyncBranchProjects,
    /// The transcript code-block run's project picker — shown when the
    /// block's own inference could not settle on a project.
    CodeBlockProjects,
    IssueTemplates,
    /// The "Change base branch" branch picker.
    RebaseBase,
    /// The "Save as prompt template" step: the query field is the file's
    /// command name, confirmed with Enter.
    SavePrompt,
    RecentPrompts,
    /// The "Search employee chats" retained-work lookup — the query field
    /// drives the daemon's history search over employee records.
    EmployeeChats,
}

/// What a resolved template fetch does next: a repo with templates shows
/// the picker, a templateless one opens the form directly, and a repo
/// `gh` cannot talk to stops the flow with its reason.
enum IssueTemplateFetch {
    ShowTemplates,
    OpenDialog,
    Toast(String),
}

/// The "Change base branch" drill-in's target and branch scan.
/// `current_base` is the session's recorded base — the row the picker
/// marks, and the `rebase --onto` upstream when another branch is picked.
struct RebaseBasePicker {
    workspace: PathBuf,
    current_base: Option<String>,
    /// The branch checked out in the worktree — it can never be a base.
    current_branch: Option<String>,
    branches: Vec<crate::git_branch::BranchEntry>,
    pending: bool,
}

#[derive(Clone, Debug)]
pub(super) struct CommandPaletteItem {
    section: PaletteSection,
    label: String,
    detail: Option<String>,
    icon: PaletteIcon,
    shortcut: Option<ShortcutHint>,
    action: PaletteAction,
    content_match: Option<crate::persistence::SessionMessageMatch>,
    search_text: String,
    order: usize,
    recency: u64,
}

impl CommandPaletteItem {
    fn command(
        section: PaletteSection,
        label: String,
        icon: &'static str,
        shortcut: Option<ShortcutHint>,
        action: PaletteAction,
        keywords: &'static str,
        order: usize,
    ) -> Self {
        let search_text = format!("{label} {keywords}");
        Self {
            section,
            label,
            detail: None,
            icon: PaletteIcon::Asset(icon),
            shortcut,
            action,
            content_match: None,
            search_text,
            order,
            recency: 0,
        }
    }
}

struct ScoredPaletteItem {
    score: u32,
    item: CommandPaletteItem,
}

/// Sync priority over the "Sync branch…" project step's usage order:
/// checkouts ahead of their upstream lead — there is work waiting to
/// publish — then checkouts behind, then everything else (untracked,
/// repo-less, or still probing). Each band keeps the order it came in
/// with, so usage still ranks within a band. `counts` holds `(ahead,
/// behind)` per project, probed snapshots only.
fn sync_branch_project_order(ordered: Vec<Uuid>, counts: &HashMap<Uuid, (u64, u64)>) -> Vec<Uuid> {
    let mut ahead = Vec::new();
    let mut behind = Vec::new();
    let mut rest = Vec::new();
    for project_id in ordered {
        match counts.get(&project_id).copied() {
            Some((ahead_count, _)) if ahead_count > 0 => ahead.push(project_id),
            Some((_, behind_count)) if behind_count > 0 => behind.push(project_id),
            _ => rest.push(project_id),
        }
    }
    ahead.extend(behind);
    ahead.extend(rest);
    ahead
}

/// Groups results by section, ordering the sections by each one's best score
/// so a strong match lifts its section above weak matches elsewhere — a
/// keyword-stuffed command must not outrank a literal custom-command hit just
/// because of a fixed section order. Ties fall back to browsing order, and the
/// stable sort preserves each section's internal score order.
fn order_sections_by_best_score(scored_results: &mut [ScoredPaletteItem]) {
    let mut best: Vec<(PaletteSection, u32)> = Vec::new();
    for scored in scored_results.iter() {
        match best
            .iter_mut()
            .find(|(section, _)| *section == scored.item.section)
        {
            Some((_, score)) => *score = (*score).max(scored.score),
            None => best.push((scored.item.section, scored.score)),
        }
    }
    best.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(a.0.query_rank().cmp(&b.0.query_rank()))
            .then(a.0.cmp(&b.0))
    });
    scored_results.sort_by_key(|scored| {
        best.iter()
            .position(|(section, _)| *section == scored.item.section)
            .unwrap_or(usize::MAX)
    });
}

fn insert_transcript_matches_after_selection(
    results: &mut Vec<CommandPaletteItem>,
    selected: &PaletteAction,
) {
    if !results.iter().any(|item| &item.action == selected)
        || !results.iter().any(|item| item.content_match.is_some())
    {
        return;
    }

    let (remaining, matches): (Vec<_>, Vec<_>) = std::mem::take(results)
        .into_iter()
        .partition(|item| &item.action == selected || item.content_match.is_none());
    *results = remaining;
    if let Some(index) = results.iter().position(|item| &item.action == selected) {
        results.splice(index + 1..index + 1, matches);
    }
}

/// Background results may reorder rows, but never override a surviving selection.
fn palette_selection_index(
    results: &[CommandPaletteItem],
    selected: Option<&PaletteAction>,
    preferred: Option<&PaletteAction>,
) -> usize {
    [selected, preferred]
        .into_iter()
        .flatten()
        .find_map(|action| results.iter().position(|item| &item.action == action))
        .unwrap_or(0)
}

fn palette_labels_match_exactly(normalized_query: &str, label: &str) -> bool {
    normalized_query == label.trim().to_lowercase()
}

fn palette_label_contains_literal_query(normalized_query: &str, label: &str) -> bool {
    let label = label.trim().to_lowercase();
    !normalized_query.is_empty()
        && (normalized_query == label
            || (normalized_query
                .chars()
                .filter(|character| !character.is_whitespace())
                .count()
                >= MIN_LITERAL_PALETTE_SUBSTRING_CHARS
                && label.contains(normalized_query)))
}

fn filter_palette_tasks(
    candidates: &[CommandPaletteItem],
    search: &crate::persistence::SessionMessageSearchQuery,
    pins: &HashMap<Uuid, u64>,
) -> Vec<ScoredPaletteItem> {
    let terms = search
        .terms
        .iter()
        .map(|term| term.to_lowercase())
        .collect::<Vec<_>>();
    let mut matches = candidates
        .iter()
        .filter(|item| {
            let metadata = item.search_text.to_lowercase();
            terms.iter().all(|term| metadata.contains(term))
        })
        // Keep the task section ahead of fuzzy commands without ranking individual tasks.
        .map(|item| ScoredPaletteItem {
            score: u32::MAX,
            item: item.clone(),
        })
        .collect::<Vec<_>>();
    matches.sort_by_key(|row| {
        let pinned = match row.item.action {
            PaletteAction::SelectTask(id) => pins.get(&id).copied(),
            _ => None,
        };
        (Reverse(pinned), Reverse(row.item.recency), row.item.order)
    });
    matches
}

/// The user-level template directory — scanned into the composer's command
/// index by `assemble_slash_commands` alongside the project's `.goddard`.
fn prompt_templates_dir(home: &Path) -> PathBuf {
    home.join(".config/goddard/commands")
}

/// A typed name to the file stem it saves as and the `/` command it becomes:
/// lowercase alphanumeric runs joined by single dashes.
fn slugify_prompt_name(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-')
        .chars()
        .take(48)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned()
}

pub(super) fn next_selection_index(selected: usize, len: usize, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let selected = selected.min(len - 1);
    Some(if delta == isize::MIN {
        0
    } else if delta == isize::MAX {
        len - 1
    } else if delta.unsigned_abs() > 1 {
        (selected as isize + delta).clamp(0, len.saturating_sub(1) as isize) as usize
    } else {
        (selected as isize + delta).rem_euclid(len as isize) as usize
    })
}

pub(super) fn palette_content_match_text(
    matched: &crate::persistence::SessionMessageMatch,
    query: &str,
    window: &Window,
    theme: Theme,
) -> StyledText {
    let (source_label, source_color) = match matched.source {
        MessageRole::User => (tr!("command_palette.you"), theme.gauge),
        MessageRole::Assistant | MessageRole::System => {
            (tr!("command_palette.agent"), theme.success)
        }
    };
    let label = format!("{source_label}: ");
    let mut text = String::with_capacity(label.len() + matched.snippet.len());
    text.push_str(&label);
    text.push_str(&matched.snippet);

    let mut normal_font = window.text_style().font();
    normal_font.weight = FontWeight::NORMAL;
    let mut emphasized_font = normal_font.clone();
    emphasized_font.weight = FontWeight::SEMIBOLD;
    let mut runs = vec![TextRun {
        len: label.len(),
        font: emphasized_font.clone(),
        color: source_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];

    let terms = crate::persistence::parse_session_message_search(query).terms;
    let match_ranges = crate::persistence::session_message_match_ranges(&matched.snippet, &terms);
    let mut push = |len: usize, font, color| {
        if len > 0 {
            runs.push(TextRun {
                len,
                font,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    };
    let mut offset = 0;
    for range in match_ranges {
        push(
            range.start - offset,
            normal_font.clone(),
            theme.text_tertiary,
        );
        push(range.len(), emphasized_font.clone(), theme.text_secondary);
        offset = range.end;
    }
    push(
        matched.snippet.len() - offset,
        normal_font,
        theme.text_tertiary,
    );
    StyledText::new(text).with_runs(runs)
}

fn command_palette_row_height(item: &CommandPaletteItem, font_size: f32) -> f32 {
    if matches!(item.action, PaletteAction::SelectTask(_)) {
        NavigationRow::STANDARD.height(font_size)
            + if item.content_match.is_some() {
                TASK_EXCERPT_HEIGHT
            } else {
                0.0
            }
    } else if item.content_match.is_some() {
        CONTENT_RESULT_ROW_HEIGHT
    } else {
        RESULT_ROW_HEIGHT
    }
}

fn should_show_command_palette_empty_state(result_count: usize, search_pending: bool) -> bool {
    result_count == 0 && !search_pending
}

/// The `after` bound an employee-chat lookup sends — `days` back from
/// `now`, saturating so a huge setting value widens to all time instead of
/// wrapping the window.
fn employee_chat_search_after(now: u64, days: u32) -> u64 {
    now.saturating_sub(u64::from(days) * 86_400)
}

/// One employee-chat hit row — the record's title, its metadata line, and
/// the excerpted passage rendered like a transcript match. The action
/// carries both ids so Enter lands on the matched message rather than the
/// chat's tail.
fn employee_chat_hit_item(
    hit: &waku_protocol::model::AgentHistorySearchHit,
    order: usize,
) -> CommandPaletteItem {
    let mut details = Vec::new();
    if let Some(person) = hit
        .person
        .as_ref()
        .filter(|person| person.as_str() != hit.title.as_str())
    {
        details.push(person.clone());
    }
    if !hit.project.is_empty() {
        details.push(hit.project.clone());
    }
    if hit.archived {
        details.push(tr!("session.archived"));
    }
    if hit.employee_expired == Some(true) {
        details.push(tr!("boss.status_expired"));
    }
    let mut search_text = format!(
        "{} {} {}",
        hit.title,
        hit.job_title.as_deref().unwrap_or_default(),
        details.join(" ")
    );
    if let Some(recorded_by) = hit.recorded_by.as_ref() {
        search_text.push(' ');
        search_text.push_str(recorded_by);
    }
    let content_match =
        (!hit.excerpt.is_empty()).then(|| crate::persistence::SessionMessageMatch {
            session_id: hit.task_id,
            message_id: hit.message_id,
            source: hit.role,
            snippet: hit.excerpt.clone(),
            relevance: None,
            session_updated_at: Some(hit.updated_at),
        });
    CommandPaletteItem {
        section: PaletteSection::EmployeeChats,
        label: hit.title.clone(),
        detail: (!details.is_empty()).then(|| details.join(" · ")),
        icon: PaletteIcon::Employee {
            session_id: hit.task_id,
            job_title: hit
                .job_title
                .as_ref()
                .filter(|job| !job.is_empty())
                .cloned()
                .map(SharedString::from),
        },
        shortcut: None,
        action: PaletteAction::OpenEmployeeChat {
            task_id: hit.task_id,
            message_id: hit.message_id,
        },
        content_match,
        search_text,
        order,
        recency: hit.updated_at,
    }
}

fn confirm_within_open_grace(opened_at: Option<Instant>, now: Instant) -> bool {
    opened_at.is_some_and(|at| now.saturating_duration_since(at) < CONFIRM_OPEN_GRACE)
}

fn same_provider_session(left: &ProviderResumeCursor, right: &ProviderResumeCursor) -> bool {
    left.provider() == right.provider() && left.native_id() == right.native_id()
}

fn command_palette_results_height(
    results: &[CommandPaletteItem],
    show_empty_state: bool,
    font_size: f32,
) -> f32 {
    let content_height = if show_empty_state {
        EMPTY_RESULTS_HEIGHT
    } else {
        let mut previous_section = None;
        results
            .iter()
            .map(|item| {
                let section_leading_height = if previous_section != Some(item.section) {
                    if item.section == PaletteSection::Providers {
                        PROVIDER_SECTION_TOP_MARGIN
                    } else {
                        SECTION_HEADER_HEIGHT
                    }
                } else {
                    0.0
                };
                if previous_section != Some(item.section) {
                    previous_section = Some(item.section);
                }
                section_leading_height + command_palette_row_height(item, font_size)
            })
            .sum()
    };
    content_height + RESULTS_BOTTOM_PADDING
}

pub(super) struct CommandPaletteUi {
    search: Entity<TextInput>,
    open: bool,
    /// Stamped on open; the Confirm action swallows an Enter inside
    /// `CONFIRM_OPEN_GRACE` of it.
    opened_at: Option<Instant>,
    focus_generation: u64,
    previous_focus: Option<FocusHandle>,
    focused_terminal: Option<Uuid>,
    view: CommandPaletteView,
    backup: merge_submit_backup::BackupPicker,
    sync_workspace: Option<(Uuid, PathBuf)>,
    results: Vec<CommandPaletteItem>,
    message_searches: QueryCache<String, Vec<crate::persistence::SessionMessageMatch>>,
    active_message_query: Option<String>,
    message_matches_query: Option<String>,
    message_matches: HashMap<Uuid, crate::persistence::SessionMessageMatch>,
    message_search_pending: bool,
    explicit_history: bool,
    commands_query: String,
    message_search_error: Option<String>,
    provider_sessions: Vec<(waku_client::DaemonKey, ProviderSessionSummary)>,
    resume_provider: ProviderKind,
    provider_sessions_pending: bool,
    provider_session_import: Option<ProviderResumeCursor>,
    provider_session_error: Option<String>,
    provider_session_status: ProviderSessionCatalogStatus,
    provider_session_generation: u64,
    worktree_search: WorktreeSearch,
    /// The project the run-script drill-in scoped to, and the scan it
    /// produced.
    run_script_project: Option<Uuid>,
    run_scripts: Vec<run_script::ProjectScript>,
    run_scripts_pending: bool,
    /// The script awaiting a location pick, and the project's worktree
    /// scan — fetched alongside the script scan so the where-to-run step is
    /// usually warm by the time a script is picked.
    run_script_script: Option<run_script::ProjectScript>,
    run_script_worktrees: Vec<RepoWorktree>,
    run_script_worktrees_pending: bool,
    run_script_generation: u64,
    /// The daemon's directory scan behind the "New task in…" picker, fetched
    /// once per view entry and filtered per keystroke.
    new_task_directories: Vec<PathBuf>,
    new_task_directories_pending: bool,
    new_task_directories_generation: u64,
    /// Set by "New incognito task in…" — the directory pick creates an
    /// incognito draft instead of an ordinary one.
    new_task_incognito: bool,
    /// The new-issue flow's resolved repository and the template scan it
    /// kicked off. `issue_repo` doubles as the availability gate: the
    /// dialog only opens once the host answered a repo.
    issue_target: Option<issue_dialog::IssueTarget>,
    issue_repo: Option<(Option<GitHubRepoRef>, GitHubAvailability)>,
    issue_templates: Vec<waku_protocol::workspace::IssueTemplate>,
    issue_templates_pending: bool,
    issue_blank_enabled: bool,
    issue_generation: u64,
    /// The worktree the "Change base branch" drill-in is rebasing, and the
    /// daemon's branch scan behind the picker.
    rebase_base: Option<RebaseBasePicker>,
    rebase_generation: u64,
    /// The "Sync branch…" project step's per-project checkout probes, keyed
    /// by project — the upstream snapshot behind each row's
    /// ahead/behind counts and the picker's sync-priority order. Projects
    /// whose probe is in flight or found no repository have no entry, and
    /// `sync_branch_generation` drops a probe superseded by a newer scan.
    sync_branch_divergence: HashMap<Uuid, BranchUpstreamSnapshot>,
    sync_branch_generation: u64,
    /// The transcript code-block run parked behind its project picker, and
    /// the candidates the block's inference already surfaced — the picker's
    /// rows lead with them.
    pub(super) code_block_run: Option<terminals::PendingCodeBlockRun>,
    code_block_candidates: Vec<Uuid>,
    /// The composer text the "Save as prompt template" step parks on entry —
    /// captured up front so a composer draft change mid-pick can't alter
    /// what lands in the file.
    save_prompt_body: Option<String>,
    /// The "Search employee chats" drill-in's daemon lookup: the issued
    /// query, the hits its last resolved reply landed, and the
    /// in-flight/error state behind them. `generation` drops a stale reply
    /// once the view or the query moved on.
    employee_search_query: Option<String>,
    employee_hits: Vec<waku_protocol::model::AgentHistorySearchHit>,
    employee_search_pending: bool,
    employee_search_error: Option<String>,
    employee_search_generation: u64,
    /// Most recent visible composer prompt, retained after send clears the field.
    pub(super) last_submitted_prompt: Option<String>,
    selected: usize,
    scroll: ScrollHandle,
    matcher: Matcher,
}

impl CommandPaletteUi {
    pub(super) fn new(search: Entity<TextInput>) -> Self {
        Self {
            search,
            open: false,
            opened_at: None,
            focus_generation: 0,
            previous_focus: None,
            focused_terminal: None,
            view: CommandPaletteView::Commands,
            backup: merge_submit_backup::BackupPicker::default(),
            sync_workspace: None,
            results: Vec::new(),
            message_searches: QueryCache::new(MESSAGE_SEARCH_CACHE_CAPACITY),
            active_message_query: None,
            message_matches_query: None,
            message_matches: HashMap::new(),
            message_search_pending: false,
            explicit_history: false,
            commands_query: String::new(),
            message_search_error: None,
            provider_sessions: Vec::new(),
            resume_provider: ProviderKind::default(),
            provider_sessions_pending: false,
            provider_session_import: None,
            provider_session_error: None,
            provider_session_status: ProviderSessionCatalogStatus::Ready,
            provider_session_generation: 0,
            worktree_search: WorktreeSearch::default(),
            run_script_project: None,
            run_scripts: Vec::new(),
            run_scripts_pending: false,
            run_script_script: None,
            run_script_worktrees: Vec::new(),
            run_script_worktrees_pending: false,
            run_script_generation: 0,
            new_task_directories: Vec::new(),
            new_task_directories_pending: false,
            new_task_directories_generation: 0,
            new_task_incognito: false,
            issue_target: None,
            issue_repo: None,
            issue_templates: Vec::new(),
            issue_templates_pending: false,
            issue_blank_enabled: true,
            issue_generation: 0,
            rebase_base: None,
            rebase_generation: 0,
            sync_branch_divergence: HashMap::new(),
            sync_branch_generation: 0,
            code_block_run: None,
            code_block_candidates: Vec::new(),
            save_prompt_body: None,
            employee_search_query: None,
            employee_hits: Vec::new(),
            employee_search_pending: false,
            employee_search_error: None,
            employee_search_generation: 0,
            last_submitted_prompt: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            // Plain config: `match_paths` biases toward path basenames, which
            // is right for file pickers but skews label/keyword scoring here.
            matcher: Matcher::new(nucleo_matcher::Config::DEFAULT),
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }
}

impl Waku {
    pub(super) fn save_prompt_as_template_action(
        &mut self,
        _: &crate::SavePromptAsTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_palette(window, cx);
        self.open_command_palette_save_prompt_view(cx);
    }

    pub(super) fn open_focus_project_action(
        &mut self,
        _: &crate::OpenFocusProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_focus_project() {
            return;
        }
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_focus_project_view(cx);
    }

    fn can_focus_project(&self) -> bool {
        self.state
            .projects
            .iter()
            .any(|project| !project.is_projectless())
    }

    pub(super) fn unfocus_project_action(
        &mut self,
        _: &crate::UnfocusProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        self.unfocus_project(cx);
    }

    pub(super) fn create_draft_action(
        &mut self,
        _: &crate::CreateDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        self.create_saved_draft(window, cx);
    }

    pub(super) fn view_drafts_action(
        &mut self,
        _: &crate::ViewDrafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        self.view_composer_drafts(false, window, cx);
    }

    pub(super) fn unarchive_action(
        &mut self,
        _: &crate::OpenUnarchive,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_unarchive_view(cx);
    }

    pub(super) fn open_resume_picker_action(
        &mut self,
        _: &OpenResumePicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_resume_view(None, cx);
    }

    /// ⌘R — the run-a-script drill-in opens straight onto its project step.
    /// A remote daemon has no local PTY, so the flow stops before the modal.
    pub(super) fn run_project_script_action(
        &mut self,
        _: &RunProjectScript,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Scripts run in a desktop terminal, so only local-daemon projects
        // qualify — refuse outright when none exist.
        if self
            .state
            .projects
            .iter()
            .all(|project| self.is_remote_project(project.id))
        {
            self.show_toast(tr!("command_palette.run_script_remote"));
            cx.notify();
            return;
        }
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_run_script_projects_view(cx);
    }

    /// ⌘⇧N — the "New task in…" drill-in opens straight onto its directory
    /// picker: fuzzy-search a directory, and the new task gets a temporary
    /// project there.
    pub(super) fn new_task_in_action(
        &mut self,
        _: &NewTaskIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_new_task_view(false, cx);
    }

    pub(super) fn toggle_command_palette_action(
        &mut self,
        _: &ToggleCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette.open {
            self.close_command_palette(window, cx);
        } else {
            self.open_command_palette(window, cx);
        }
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One picker at a time; closing first restores the finder's recorded
        // focus so the palette captures the element that was really focused.
        if self.file_finder.is_open() {
            self.close_file_finder(window, cx);
        }
        // Big Picture swallows the palette's own chords, so a global like
        // "New task in…" is the only way here while it is up — the overlay
        // yields rather than leave the palette hidden behind its scrim.
        if self.big_picture.is_open() {
            self.close_big_picture(window, cx);
        }
        let open_menus = self
            .menus
            .borrow()
            .values()
            .filter(|menu| menu.is_open())
            .cloned()
            .collect::<Vec<_>>();
        // A focused picker input disappears when its menu closes. Restore to a
        // durable surface instead of remembering that soon-detached handle.
        self.command_palette.focused_terminal = self.focused_terminal_id(window, cx);
        self.command_palette.previous_focus = if open_menus.is_empty() {
            window.focused(cx)
        } else if self.settings_page.is_some() {
            Some(self.settings_focus.clone())
        } else {
            Some(self.composer_focus(cx))
        };

        self.command_palette.open = true;
        self.command_palette.explicit_history = false;
        self.command_palette.opened_at = Some(Instant::now());
        self.command_palette.focus_generation =
            self.command_palette.focus_generation.wrapping_add(1);
        self.command_palette.message_searches.clear();
        self.command_palette.message_search_error = None;
        self.command_palette.active_message_query = None;
        self.command_palette.message_matches_query = None;
        self.command_palette.message_matches.clear();
        self.command_palette.message_search_pending = false;
        self.command_palette.provider_sessions.clear();
        self.command_palette.provider_sessions_pending = false;
        self.command_palette.provider_session_import = None;
        self.command_palette.provider_session_error = None;
        self.command_palette.provider_session_generation = self
            .command_palette
            .provider_session_generation
            .wrapping_add(1);
        self.command_palette.run_script_project = None;
        self.command_palette.run_scripts.clear();
        self.command_palette.run_scripts_pending = false;
        self.command_palette.run_script_script = None;
        self.command_palette.run_script_worktrees.clear();
        self.command_palette.run_script_worktrees_pending = false;
        self.command_palette.run_script_generation =
            self.command_palette.run_script_generation.wrapping_add(1);
        self.command_palette.new_task_directories.clear();
        self.command_palette.new_task_directories_pending = false;
        self.command_palette.new_task_directories_generation = self
            .command_palette
            .new_task_directories_generation
            .wrapping_add(1);
        self.command_palette.new_task_incognito = false;
        self.command_palette.issue_target = None;
        self.command_palette.issue_repo = None;
        self.command_palette.issue_templates.clear();
        self.command_palette.issue_templates_pending = false;
        self.command_palette.issue_blank_enabled = true;
        self.command_palette.issue_generation =
            self.command_palette.issue_generation.wrapping_add(1);
        self.command_palette.save_prompt_body = None;
        self.command_palette.employee_search_query = None;
        self.command_palette.employee_hits.clear();
        self.command_palette.employee_search_pending = false;
        self.command_palette.employee_search_error = None;
        self.command_palette.employee_search_generation = self
            .command_palette
            .employee_search_generation
            .wrapping_add(1);
        let focus_generation = self.command_palette.focus_generation;
        self.command_palette.commands_query.clear();
        self.show_palette_commands(cx);
        // The Prompts section draws from the composer's command index —
        // kick discovery now so a cold open doesn't show an empty library.
        self.refresh_composer_sources(cx);
        self.refresh_command_palette_results("", false, cx);

        // Closing an open GPUI menu can call its toggle observers back into
        // this entity, so release this action listener's mutable borrow first.
        if !open_menus.is_empty() {
            window.defer(cx, move |window, cx| {
                for menu in open_menus {
                    menu.close(window, cx);
                }
            });
        }

        // The palette is deferred onto GPUI's overlay plane. Wait for that
        // subtree to join the dispatch tree before handing focus to its input.
        let focus = self.command_palette.search.read(cx).focus();
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let mut should_focus = false;
                let _ = weak.update(cx, |this, _| {
                    should_focus = this.command_palette.open
                        && this.command_palette.focus_generation == focus_generation;
                });
                if should_focus {
                    window.focus(&focus, cx);
                }
            });
        });
        cx.notify();
    }

    pub(super) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.command_palette.open {
            return;
        }
        self.command_palette.open = false;
        self.command_palette.worktree_search.generation = self
            .command_palette
            .worktree_search
            .generation
            .wrapping_add(1);
        self.command_palette.opened_at = None;
        self.command_palette.focus_generation =
            self.command_palette.focus_generation.wrapping_add(1);
        self.command_palette.active_message_query = None;
        self.command_palette.message_search_pending = false;
        self.command_palette.provider_sessions_pending = false;
        self.command_palette.provider_session_import = None;
        self.command_palette.provider_session_generation = self
            .command_palette
            .provider_session_generation
            .wrapping_add(1);
        self.command_palette.run_scripts_pending = false;
        self.command_palette.run_script_worktrees_pending = false;
        self.command_palette.run_script_generation =
            self.command_palette.run_script_generation.wrapping_add(1);
        self.command_palette.new_task_directories_pending = false;
        self.command_palette.new_task_directories_generation = self
            .command_palette
            .new_task_directories_generation
            .wrapping_add(1);
        self.command_palette.new_task_incognito = false;
        self.command_palette.issue_templates_pending = false;
        self.command_palette.issue_generation =
            self.command_palette.issue_generation.wrapping_add(1);
        self.command_palette.employee_search_pending = false;
        self.command_palette.employee_search_generation = self
            .command_palette
            .employee_search_generation
            .wrapping_add(1);
        self.command_palette.code_block_run = None;
        self.command_palette.code_block_candidates.clear();
        if let Some(previous_focus) = self.command_palette.previous_focus.take() {
            window.focus(&previous_focus, cx);
        }
        cx.notify();
    }

    fn leave_command_palette_resume_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.provider_sessions.clear();
        self.command_palette.provider_sessions_pending = false;
        self.command_palette.provider_session_import = None;
        self.command_palette.provider_session_error = None;
        self.command_palette.provider_session_generation = self
            .command_palette
            .provider_session_generation
            .wrapping_add(1);
        let query = self.show_palette_commands(cx);
        self.refresh_command_palette_results(&query, false, cx);
        cx.notify();
    }

    fn leave_command_palette_resume_provider_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::Resume;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.resume_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_run_script_projects_view(&mut self, cx: &mut Context<Self>) {
        self.qa_project_picker = None;
        self.command_palette.view = CommandPaletteView::RunScriptProjects;
        self.command_palette.run_script_project = None;
        self.command_palette.run_scripts.clear();
        self.command_palette.run_scripts_pending = false;
        self.command_palette.run_script_script = None;
        self.command_palette.run_script_worktrees.clear();
        self.command_palette.run_script_worktrees_pending = false;
        self.command_palette.run_script_generation =
            self.command_palette.run_script_generation.wrapping_add(1);
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.run_script_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_remove_project_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::RemoveProject;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.remove_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_unarchive_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::Unarchive;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.unarchive_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_focus_project_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::FocusProject;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.focus_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_friends_view(
        &mut self,
        view: CommandPaletteView,
        cx: &mut Context<Self>,
    ) {
        self.command_palette.view = view;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(
                tr!(match view {
                    CommandPaletteView::SyncProjects(_) | CommandPaletteView::ShareProjects =>
                        "command_palette.share_project_placeholder",
                    CommandPaletteView::SyncTargets(_, false) =>
                        "command_palette.sync_host_placeholder",
                    _ => "command_palette.share_friend_placeholder",
                }),
                cx,
            );
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    /// The project is picked: swap the picker to its scripts and scan its
    /// root off the UI thread, generation-guarded like the resume fetch.
    /// The next step's worktree scan rides along so it is usually resolved
    /// before a script is picked.
    fn open_command_palette_run_scripts_view(
        &mut self,
        project_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            return;
        };
        let root = project.path.clone();
        self.command_palette.view = CommandPaletteView::RunScripts;
        self.command_palette.run_script_project = Some(project_id);
        self.command_palette.run_script_script = None;
        self.command_palette.run_scripts.clear();
        self.command_palette.run_scripts_pending = true;
        self.command_palette.run_script_worktrees.clear();
        self.command_palette.run_script_worktrees_pending = true;
        self.command_palette.run_script_generation =
            self.command_palette.run_script_generation.wrapping_add(1);
        let generation = self.command_palette.run_script_generation;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.run_script_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();

        let script_root = root.clone();
        cx.spawn(async move |waku, cx| {
            let scripts = cx
                .background_executor()
                .spawn(async move { run_script::discover_project_scripts(&script_root) })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.run_script_generation != generation
                    || waku.command_palette.run_script_project != Some(project_id)
                {
                    return;
                }
                waku.command_palette.run_scripts_pending = false;
                waku.command_palette.run_scripts = scripts;
                if waku.command_palette.view == CommandPaletteView::RunScripts {
                    let query = waku.command_palette.search.read(cx).content().to_owned();
                    waku.refresh_command_palette_results(&query, true, cx);
                }
                cx.notify();
            });
        })
        .detach();

        let workspace = self.workspace_client_for_project(project_id);
        let window_handle = window.window_handle();
        cx.spawn(async move |waku, cx| {
            let worktrees = cx
                .background_executor()
                .spawn(async move {
                    let entries = workspace
                        .and_then(|workspace| {
                            workspace
                                .request(waku_client::WorkspaceOperation::ListWorktrees {
                                    cwd: root.clone(),
                                    skip_status: false,
                                })
                                .ok()
                        })
                        .and_then(|result| match result {
                            waku_client::WorkspaceResult::RepoWorktrees { entries } => entries,
                            _ => None,
                        })
                        .unwrap_or_default();
                    // A linked worktree whose project directory is missing
                    // could only host a failing run — drop it here rather
                    // than stat it on the picker's keystroke path.
                    let main = entries
                        .iter()
                        .find(|worktree| worktree.is_main)
                        .map(|worktree| worktree.path.clone());
                    let relative = main
                        .as_deref()
                        .and_then(|main| root.strip_prefix(main).ok())
                        .map(Path::to_path_buf);
                    entries
                        .into_iter()
                        .filter(|worktree| {
                            worktree.is_main
                                || match &relative {
                                    Some(relative) => worktree.path.join(relative).is_dir(),
                                    None => worktree.path.is_dir(),
                                }
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let outcome = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.run_script_generation != generation
                    || waku.command_palette.run_script_project != Some(project_id)
                {
                    return None;
                }
                waku.command_palette.run_script_worktrees_pending = false;
                waku.command_palette.run_script_worktrees = worktrees;
                if waku.command_palette.view != CommandPaletteView::RunScriptWorktrees {
                    return None;
                }
                let locations = waku.run_script_locations(project_id);
                if locations.len() <= 1 {
                    return waku
                        .command_palette
                        .run_script_script
                        .clone()
                        .map(|script| (script, locations.into_iter().next()));
                }
                let query = waku.command_palette.search.read(cx).content().to_owned();
                waku.refresh_command_palette_results(&query, false, cx);
                cx.notify();
                None
            });
            let Ok(Some((script, location))) = outcome else {
                return;
            };
            // The picker was waiting on this scan and it still offers a
            // single location — run it rather than park on a one-row step.
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = waku.update(cx, |waku, cx| {
                    waku.close_command_palette(window, cx);
                    let Some(location) = location else {
                        return;
                    };
                    waku.run_project_script(project_id, script, location.target, window, cx);
                });
            });
        })
        .detach();
    }

    /// The script is picked: when the repo offers more than one place to
    /// run it the where-to-run step asks which — the task's own workspace
    /// leads, then the local checkout, then the repo's foreign worktrees.
    /// A single-location step skips itself and runs like the pick always
    /// did; a still-pending scan shows the step's loading row and its
    /// resolution makes the same call.
    fn open_command_palette_run_script_worktrees_view(
        &mut self,
        project_id: Uuid,
        script: run_script::ProjectScript,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette.run_script_script = Some(script.clone());
        if !self.command_palette.run_script_worktrees_pending {
            let locations = self.run_script_locations(project_id);
            if locations.len() <= 1 {
                self.close_command_palette(window, cx);
                if let Some(location) = locations.into_iter().next() {
                    self.run_project_script(project_id, script, location.target, window, cx);
                }
                return;
            }
        }
        self.command_palette.view = CommandPaletteView::RunScriptWorktrees;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.run_script_worktree_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    /// The where-to-run rows for the picked project — see
    /// `run_script::script_run_locations` for the ordering and filtering.
    fn run_script_locations(&self, project_id: Uuid) -> Vec<run_script::ScriptRunLocation> {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            return Vec::new();
        };
        run_script::script_run_locations(
            project.id,
            &project.path,
            self.selected_session(),
            &self.state.sessions,
            &self.command_palette.run_script_worktrees,
            self.home_directory.as_deref(),
        )
    }

    /// The "Change base branch" drill-in: snapshot the composer session's
    /// worktree and recorded base, then scan its branches off the UI
    /// thread, generation-guarded like the run-script fetch.
    fn open_command_palette_rebase_base_view(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.composer_session() else {
            return;
        };
        if !session.has_started() || session.is_busy() {
            return;
        }
        let SessionWorkspace::Worktree { base_branch, .. } = &session.workspace else {
            return;
        };
        let current_base = base_branch.clone();
        let Some(workspace) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let generation = self.command_palette.rebase_generation.wrapping_add(1);
        self.command_palette.rebase_generation = generation;
        self.command_palette.rebase_base = Some(RebaseBasePicker {
            workspace: workspace.clone(),
            current_base: current_base.clone(),
            current_branch: None,
            branches: Vec::new(),
            pending: true,
        });
        self.command_palette.view = CommandPaletteView::RebaseBase;
        let placeholder = match &current_base {
            Some(base) => tr!(
                "command_palette.rebase_base_placeholder",
                base = base.clone()
            ),
            None => tr!("command_palette.rebase_base_placeholder_unknown"),
        };
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();

        let Some(client) = self.workspace_client_for_path(&workspace) else {
            if let Some(picker) = self.command_palette.rebase_base.as_mut() {
                picker.pending = false;
            }
            self.refresh_command_palette_results("", false, cx);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(waku_client::WorkspaceOperation::InspectBranchMetadata {
                        cwd: workspace,
                        identity_only: false,
                    })
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.rebase_generation != generation
                    || waku.command_palette.view != CommandPaletteView::RebaseBase
                {
                    return;
                }
                let Some(picker) = waku.command_palette.rebase_base.as_mut() else {
                    return;
                };
                picker.pending = false;
                match result {
                    Ok(waku_client::WorkspaceResult::BranchMetadata {
                        snapshot: Some(snapshot),
                    }) => {
                        picker.current_branch = snapshot.current;
                        picker.branches = snapshot.branches;
                    }
                    Ok(_) => {}
                    Err(error) => waku.show_toast(error.to_string()),
                }
                let query = waku.command_palette.search.read(cx).content().to_owned();
                waku.refresh_command_palette_results(&query, false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Esc on a drill-in's entry step lands on the regular palette,
    /// matching the resume picker's drill-out.
    fn leave_command_palette_drill_in_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.code_block_run = None;
        self.command_palette.code_block_candidates.clear();
        let query = self.show_palette_commands(cx);
        self.refresh_command_palette_results(&query, false, cx);
        cx.notify();
    }

    /// "Save as prompt template" parks the composer's text and switches the
    /// field to naming — the query becomes the command's file stem.
    fn open_command_palette_save_prompt_view(&mut self, cx: &mut Context<Self>) {
        let current = self.composer.read(cx).content(cx).trim().to_owned();
        let body = if current.is_empty() {
            self.command_palette
                .last_submitted_prompt
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_owned()
        } else {
            current
        };
        if body.is_empty() {
            self.show_toast(tr!("prompt_templates.nothing_to_save"));
            cx.notify();
            return;
        }
        self.command_palette.save_prompt_body = Some(body);
        self.command_palette.view = CommandPaletteView::SavePrompt;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.save_prompt_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_recent_prompts_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::RecentPrompts;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("recent_prompts.menu_header"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn refresh_command_palette_recent_prompts_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim().to_lowercase();
        self.command_palette.results = self
            .state
            .recent_prompts
            .iter()
            .enumerate()
            .filter_map(|(index, draft)| {
                if !super::recent_prompts::recent_prompt_matches(draft, &query) {
                    return None;
                }
                let label = super::recent_prompts::recent_prompt_label(draft);
                Some(CommandPaletteItem::command(
                    PaletteSection::Prompts,
                    label,
                    "icons/rotate-ccw.svg",
                    None,
                    PaletteAction::RestoreRecentPrompt(index),
                    "restore recent prompt submitted history composer",
                    index,
                ))
            })
            .collect();
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// One row whose label tracks the typed name — the slug the file and the
    /// `/` command will share — so Enter always confirms the visible choice.
    fn refresh_command_palette_save_prompt_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let slug = slugify_prompt_name(query);
        let (label, detail) = if slug.is_empty() {
            (
                tr!("command_palette.save_prompt"),
                tr!("command_palette.save_prompt_name_hint"),
            )
        } else {
            let detail = self
                .home_directory
                .as_deref()
                .map(|home| prompt_templates_dir(home).join(format!("{slug}.md")))
                .map(|path| {
                    tr!(
                        "command_palette.save_prompt_path_hint",
                        path =
                            settings::abbreviate_home_path(&path, self.home_directory.as_deref())
                    )
                })
                .unwrap_or_else(|| tr!("command_palette.save_prompt_name_hint"));
            (
                tr!("command_palette.save_prompt_named", name = slug.clone()),
                detail,
            )
        };
        self.command_palette.results = vec![CommandPaletteItem {
            section: PaletteSection::Prompts,
            label,
            detail: Some(detail),
            icon: PaletteIcon::Asset("icons/plus.svg"),
            shortcut: None,
            action: PaletteAction::SavePromptAs(slug),
            content_match: None,
            search_text: String::new(),
            order: 0,
            recency: 0,
        }];
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// "Search employee chats…" — a read-only lookup over the local
    /// daemon's retained employee records (expired, retired, and archived
    /// included) bounded to the settings window. An empty field lists the
    /// window's recent chats.
    fn open_command_palette_employee_search_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::EmployeeChats;
        self.command_palette.employee_search_query = None;
        self.command_palette.employee_hits.clear();
        self.command_palette.employee_search_pending = false;
        self.command_palette.employee_search_error = None;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.employee_search_placeholder"), cx);
            input.clear(cx);
        });
        self.schedule_employee_chat_search("", cx);
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    /// Debounce the employee-chat lookup behind the view's query — each
    /// distinct text issues at most one daemon request, and a superseded
    /// generation's reply never lands.
    fn schedule_employee_chat_search(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_owned();
        self.command_palette.employee_search_query = Some(query.clone());
        self.command_palette.employee_search_pending = true;
        self.command_palette.employee_search_error = None;
        let generation = self
            .command_palette
            .employee_search_generation
            .wrapping_add(1);
        self.command_palette.employee_search_generation = generation;
        let Some(client) = self
            .daemons
            .supervisor(waku_client::DaemonKey::Local)
            .map(|supervisor| supervisor.client())
        else {
            self.command_palette.employee_search_pending = false;
            self.command_palette.employee_search_error = Some(tr!("boss.unreachable"));
            return;
        };
        let days = self.state.employee_chat_search_days;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(MESSAGE_SEARCH_DEBOUNCE)
                .await;
            let current = this
                .update(cx, |this, _| {
                    this.command_palette.open
                        && this.command_palette.view == CommandPaletteView::EmployeeChats
                        && this.command_palette.employee_search_generation == generation
                        && this.command_palette.employee_search_query.as_deref()
                            == Some(query.as_str())
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let response = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss {
                            operation: waku_client::boss::BossOperation::HistorySearch {
                                query,
                                project: None,
                                person: None,
                                after: Some(
                                    employee_chat_search_after(unix_time(), days).to_string(),
                                ),
                                before: None,
                                kind: Some(waku_protocol::model::HistorySourceKind::Employee),
                                limit: Some(EMPLOYEE_CHAT_SEARCH_LIMIT),
                                offset: 0,
                            },
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.command_palette.open
                    || this.command_palette.view != CommandPaletteView::EmployeeChats
                    || this.command_palette.employee_search_generation != generation
                {
                    return;
                }
                this.command_palette.employee_search_pending = false;
                match response {
                    Ok(waku_client::ResponsePayload::Boss {
                        result: waku_client::boss::BossResult::HistorySearch { result },
                    }) => {
                        this.command_palette.employee_hits = result.hits;
                        this.command_palette.employee_search_error = None;
                    }
                    Ok(_) => {
                        // A mismatched reply clears the rows too — stale
                        // hits under a new query would read as current.
                        this.command_palette.employee_hits.clear();
                        this.command_palette.employee_search_error =
                            Some(tr!("boss.unexpected_response"));
                    }
                    Err(error) => {
                        this.command_palette.employee_hits.clear();
                        this.command_palette.employee_search_error = Some(error.to_string());
                    }
                }
                let query = this.command_palette.search.read(cx).content().to_owned();
                this.refresh_command_palette_results(&query, false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The drill-in lists the daemon's hits verbatim — the search already
    /// matched and ranked them; while the next request is in flight the
    /// last landed page stays on screen.
    fn refresh_command_palette_employee_results(&mut self, preserve_selection: bool) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        self.command_palette.results = self
            .command_palette
            .employee_hits
            .iter()
            .enumerate()
            .map(|(order, hit)| employee_chat_hit_item(hit, order))
            .collect();
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// Write the parked composer text as `<slug>.md` under the user commands
    /// directory. Validation failures keep the naming step open so the typed
    /// name — and the parked draft — survive the toast.
    fn save_prompt_template(&mut self, slug: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.home_directory.clone() else {
            self.close_command_palette(window, cx);
            self.show_toast(tr!("prompt_templates.no_home"));
            cx.notify();
            return;
        };
        if slug.is_empty() {
            self.show_toast(tr!("prompt_templates.name_required"));
            cx.notify();
            return;
        }
        let Some(body) = self.command_palette.save_prompt_body.clone() else {
            self.close_command_palette(window, cx);
            self.show_toast(tr!("prompt_templates.nothing_to_save"));
            cx.notify();
            return;
        };
        let dir = prompt_templates_dir(&home);
        let path = dir.join(format!("{slug}.md"));
        if path.exists() {
            self.show_toast(tr!("prompt_templates.exists", name = slug.to_owned()));
            cx.notify();
            return;
        }
        self.close_command_palette(window, cx);
        let slug = slug.to_owned();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(&path, body)
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                match result {
                    Ok(()) => {
                        waku.invalidate_composer_sources(cx);
                        waku.show_success_toast(tr!("prompt_templates.saved", name = slug.clone()));
                    }
                    Err(error) => {
                        waku.show_toast(tr!(
                            "prompt_templates.save_failed",
                            error = error.to_string()
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Entering "New task in…" starts one directory scan — the daemon walks
    /// the search roots, the picker fuzzy-filters the result per keystroke.
    /// The generation guard keeps a superseded scan from landing after Esc
    /// or a re-entry.
    pub(super) fn open_command_palette_new_task_view(
        &mut self,
        incognito: bool,
        cx: &mut Context<Self>,
    ) {
        if incognito {
            let return_focus = self.command_palette.search.read(cx).focus_handle(cx);
            if self.require_incognito_disclosure(
                crate::app::incognito_dialog::IncognitoDisclosureAction::NewTaskIn,
                return_focus,
                cx,
            ) {
                return;
            }
        }
        self.command_palette.view = CommandPaletteView::NewTaskIn;
        self.command_palette.new_task_incognito = incognito;
        self.command_palette.new_task_directories.clear();
        self.command_palette.new_task_directories_pending = true;
        self.command_palette.new_task_directories_generation = self
            .command_palette
            .new_task_directories_generation
            .wrapping_add(1);
        let generation = self.command_palette.new_task_directories_generation;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.new_task_in_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();

        // Home covers the usual layouts (~/dev/repo, ~/repos/x); each known
        // project's parent adds whatever lives outside it.
        let mut roots = self.home_directory.iter().cloned().collect::<Vec<_>>();
        roots.extend(
            self.state
                .projects
                .iter()
                .filter(|project| !project.is_projectless())
                .filter_map(|project| project.path.parent().map(Path::to_path_buf)),
        );
        roots.sort();
        roots.dedup();
        let workspace = waku_client::WorkspaceClient::new(self.daemon.client());
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::SearchDirectories {
                        roots,
                        max_depth: DIRECTORY_SEARCH_DEPTH,
                        cap: DIRECTORY_SEARCH_CAP,
                    })? {
                        waku_client::WorkspaceResult::Directories { paths } => Ok(paths),
                        _ => anyhow::bail!("the daemon returned an invalid directory response"),
                    }
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.new_task_directories_generation != generation
                {
                    return;
                }
                waku.command_palette.new_task_directories_pending = false;
                match result {
                    Ok(paths) => waku.command_palette.new_task_directories = paths,
                    Err(error) => {
                        waku.show_toast(tr!(
                            "command_palette.directory_search_failed",
                            error = error
                        ));
                    }
                }
                if waku.command_palette.view == CommandPaletteView::NewTaskIn {
                    let query = waku.command_palette.search.read(cx).content().to_owned();
                    waku.refresh_command_palette_results(&query, false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "New GitHub Issue": infer the repository from the active surface and
    /// go straight to the template step; only when nothing maps to a repo
    /// does the project step show.
    fn start_issue_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.infer_issue_target(cx) {
            Some(target) => self.begin_issue_template_fetch(target, window, cx),
            None => self.open_command_palette_issue_projects_view(cx),
        }
    }

    /// Where a new issue lands, decided by what the user is looking at: the
    /// selected terminal first, then the selected session, then the
    /// selected project. A local candidate that is not inside a git
    /// repository does not count as an inference; a remote project's
    /// repo-ness is its daemon's to confirm during the fetch.
    fn infer_issue_target(&self, cx: &App) -> Option<issue_dialog::IssueTarget> {
        if let Some(terminal_id) = self.selected_terminal {
            // Session-owned terminals file under their task's workspace.
            let session_id = self
                .terminal_records
                .get(&terminal_id)
                .and_then(|record| record.session);
            if let Some(target) = session_id
                .and_then(|id| self.state.sessions.iter().find(|session| session.id == id))
                .and_then(|session| self.issue_target_for_session(session))
            {
                return Some(target);
            }
            if let Some(target) = self
                .terminal_cwd(terminal_id, cx)
                .and_then(|cwd| self.issue_target_for_path(&cwd, None))
            {
                return Some(target);
            }
        }
        if let Some(target) = self
            .selected_session()
            .and_then(|session| self.issue_target_for_session(session))
        {
            return Some(target);
        }
        self.selected_project()
            .filter(|project| !project.is_projectless())
            .and_then(|project| self.issue_target_for_path(&project.path, Some(project.id)))
    }

    /// A session's workspace — its worktree checkout when it has one —
    /// rooted at the enclosing repository. The project id comes along so
    /// the created issue can deep-link into the GitHub browser.
    fn issue_target_for_session(
        &self,
        session: &AgentSession,
    ) -> Option<issue_dialog::IssueTarget> {
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)?;
        if project.is_projectless() {
            return None;
        }
        let workspace = self.workspace_path_for_session(session)?;
        // A remote project's repository lives on its host's filesystem —
        // `nearest_repo_root` cannot see it, so the workspace path goes
        // straight to the daemon and the fetch validates the repo there.
        let cwd = if self.is_remote_project(project.id) {
            workspace.to_path_buf()
        } else {
            terminals::nearest_repo_root(workspace)?
        };
        Some(issue_dialog::IssueTarget {
            cwd,
            project: Some(project.id),
        })
    }

    /// `path`'s enclosing repository, plus the project that owns it when
    /// one's root contains — or is contained by — the repo root. A checkout
    /// outside every project still works; the "View" toast then falls back
    /// to the browser.
    fn issue_target_for_path(
        &self,
        path: &Path,
        project: Option<Uuid>,
    ) -> Option<issue_dialog::IssueTarget> {
        let remote = project.is_some_and(|id| self.is_remote_project(id));
        let root = if remote {
            path.to_path_buf()
        } else {
            terminals::nearest_repo_root(path)?
        };
        let project = project.or_else(|| {
            self.state
                .projects
                .iter()
                .filter(|project| !project.is_projectless())
                .filter(|project| {
                    root.starts_with(&project.path) || project.path.starts_with(&root)
                })
                .max_by_key(|project| project.path.components().count())
                .map(|project| project.id)
        });
        Some(issue_dialog::IssueTarget { cwd: root, project })
    }

    /// The template step doubles as the availability gate: the repo
    /// resolve and the template scan land together, and only a real
    /// GitHub repo reaches the picker or the dialog.
    fn begin_issue_template_fetch(
        &mut self,
        target: issue_dialog::IssueTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette.issue_target = Some(target.clone());
        self.command_palette.issue_repo = None;
        self.command_palette.issue_templates.clear();
        self.command_palette.issue_templates_pending = true;
        self.command_palette.issue_blank_enabled = true;
        self.command_palette.issue_generation =
            self.command_palette.issue_generation.wrapping_add(1);
        let generation = self.command_palette.issue_generation;
        self.command_palette.view = CommandPaletteView::IssueTemplates;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.issue_template_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();

        // The request routes to the daemon that owns the path — an offline
        // remote owner gets the disconnected treatment, never the local
        // daemon's filesystem.
        let Some(workspace) = self.workspace_client_for_path(&target.cwd) else {
            self.close_command_palette(window, cx);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let window_handle = window.window_handle();
        let cwd = target.cwd.clone();
        cx.spawn(async move |waku, cx| {
            let (templates, repo, availability) = cx
                .background_executor()
                .spawn(async move {
                    let templates = match workspace.request(
                        waku_client::WorkspaceOperation::ListIssueTemplates { cwd: cwd.clone() },
                    ) {
                        Ok(waku_client::WorkspaceResult::IssueTemplates {
                            entries,
                            blank_issues_enabled,
                        }) => Some((entries, blank_issues_enabled)),
                        _ => None,
                    };
                    let (repo, availability) = match workspace
                        .request(waku_client::WorkspaceOperation::ResolveGitHubRepo { cwd })
                    {
                        Ok(waku_client::WorkspaceResult::GitHubRepo { repo, availability }) => {
                            (repo, availability)
                        }
                        _ => (None, GitHubAvailability::Unavailable),
                    };
                    (templates, repo, availability)
                })
                .await;
            let outcome = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open || waku.command_palette.issue_generation != generation
                {
                    return None;
                }
                waku.command_palette.issue_templates_pending = false;
                match availability {
                    GitHubAvailability::MissingCli => {
                        return Some(IssueTemplateFetch::Toast(tr!("github.install_gh")));
                    }
                    GitHubAvailability::Unauthenticated => {
                        return Some(IssueTemplateFetch::Toast(tr!("github.auth_gh")));
                    }
                    GitHubAvailability::Unavailable => {
                        return Some(IssueTemplateFetch::Toast(tr!("github.unavailable")));
                    }
                    GitHubAvailability::Ready => {}
                }
                let Some(repo) = repo else {
                    return Some(IssueTemplateFetch::Toast(tr!("github.not_a_repo")));
                };
                waku.command_palette.issue_repo = Some((Some(repo), availability));
                // A template-read failure degrades to the plain form — the
                // create submit surfaces real errors itself.
                let (entries, blank_issues_enabled) = templates.unwrap_or_default();
                waku.command_palette.issue_blank_enabled = blank_issues_enabled;
                if entries.is_empty() {
                    return Some(IssueTemplateFetch::OpenDialog);
                }
                waku.command_palette.issue_templates = entries;
                if waku.command_palette.view == CommandPaletteView::IssueTemplates {
                    let query = waku.command_palette.search.read(cx).content().to_owned();
                    waku.refresh_command_palette_results(&query, false, cx);
                }
                Some(IssueTemplateFetch::ShowTemplates)
            });
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = waku.update(cx, |waku, cx| match outcome.ok().flatten() {
                    Some(IssueTemplateFetch::Toast(message)) => {
                        waku.close_command_palette(window, cx);
                        waku.show_toast(message);
                        cx.notify();
                    }
                    Some(IssueTemplateFetch::OpenDialog) => {
                        waku.close_command_palette(window, cx);
                        waku.open_issue_dialog_from_palette(None, window, cx);
                    }
                    Some(IssueTemplateFetch::ShowTemplates) | None => {}
                });
            });
        })
        .detach();
    }

    /// Esc on the directory step lands on the regular palette, matching the
    /// run-script drill-out.
    fn leave_command_palette_new_task_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.new_task_directories_pending = false;
        self.command_palette.new_task_directories_generation = self
            .command_palette
            .new_task_directories_generation
            .wrapping_add(1);
        let query = self.show_palette_commands(cx);
        self.refresh_command_palette_results(&query, false, cx);
        cx.notify();
    }

    fn open_command_palette_issue_projects_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::IssueProjects;
        self.command_palette.issue_target = None;
        self.command_palette.issue_templates.clear();
        self.command_palette.issue_templates_pending = false;
        self.command_palette.issue_generation =
            self.command_palette.issue_generation.wrapping_add(1);
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.issue_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    /// "Sync branch…" found no repository in context: the palette offers a
    /// project to run it in — a pick re-enters the branch picker rooted at
    /// that project, Esc lands back on the regular palette. Each project's
    /// upstream counts probe in behind the rows; the list re-sorts into
    /// ahead / behind / neither bands as they land.
    fn open_command_palette_sync_branch_projects_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::SyncBranchProjects;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.sync_branch_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        self.fetch_sync_branch_project_divergence(cx);
        cx.notify();
    }

    /// Whether the palette is sitting on the "Sync branch…" project step —
    /// the gate a landed Git operation checks before re-probing its counts.
    pub(super) fn sync_branch_projects_open(&self) -> bool {
        self.command_palette.open
            && self.command_palette.view == CommandPaletteView::SyncBranchProjects
    }

    /// Probe every listed project's checkout for the upstream counts the
    /// "Sync branch…" project step rows and bands are built from. Each
    /// project gets one probe on its own daemon, with the answer landing
    /// in `sync_branch_divergence` and rebuilding the picker while it is
    /// still up. A landed Git operation re-runs this so a keep-open sync's
    /// post-sync counts replace the stale ones.
    pub(super) fn fetch_sync_branch_project_divergence(&mut self, cx: &mut Context<Self>) {
        self.command_palette.sync_branch_generation =
            self.command_palette.sync_branch_generation.wrapping_add(1);
        let generation = self.command_palette.sync_branch_generation;
        let probes = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless())
            .filter_map(|project| {
                self.workspace_client_for_path(&project.path)
                    .map(|client| (project.id, project.path.clone(), client))
            })
            .collect::<Vec<_>>();
        for (project_id, path, client) in probes {
            cx.spawn(async move |waku, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        client.request(waku_client::WorkspaceOperation::InspectUpstreamStatus {
                            cwd: path,
                        })
                    })
                    .await;
                let _ = waku.update(cx, |waku, cx| {
                    if waku.command_palette.sync_branch_generation != generation {
                        return;
                    }
                    match result {
                        Ok(waku_client::WorkspaceResult::UpstreamStatus {
                            snapshot: Some(snapshot),
                        }) => {
                            waku.command_palette
                                .sync_branch_divergence
                                .insert(project_id, snapshot);
                        }
                        Ok(waku_client::WorkspaceResult::UpstreamStatus { snapshot: None }) => {
                            waku.command_palette
                                .sync_branch_divergence
                                .remove(&project_id);
                        }
                        _ => {}
                    }
                    if waku.sync_branch_projects_open() {
                        let query = waku.command_palette.search.read(cx).content().to_owned();
                        waku.refresh_command_palette_results(&query, true, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The branch picker's entry to that fallback, reached from ⌘S or the
    /// palette command where the palette may be closed — open it first,
    /// then swap straight to the project step.
    pub(super) fn prompt_sync_branch_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.open_command_palette_sync_branch_projects_view(cx);
    }

    /// A boss-surface code block's inference could not settle on a project —
    /// the palette asks over the local projects, `candidates` first, and the
    /// picked project's root runs the parked block. Every path a desktop
    /// terminal could take being remote stops the flow with a toast instead.
    pub(super) fn prompt_code_block_project(
        &mut self,
        run: terminals::PendingCodeBlockRun,
        candidates: Vec<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .projects
            .iter()
            .all(|project| self.is_remote_project(project.id))
        {
            self.show_toast(tr!("code_block.no_local_workspace"));
            cx.notify();
            return;
        }
        self.command_palette.code_block_run = Some(run);
        self.command_palette.code_block_candidates = candidates;
        if !self.command_palette.open {
            self.open_command_palette(window, cx);
        }
        self.command_palette.view = CommandPaletteView::CodeBlockProjects;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.code_block_project_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    /// The picker picked — or skipped — a template; the dialog is a
    /// separate surface, so the palette hands it the resolved target and
    /// repo after closing.
    fn open_issue_dialog_from_palette(
        &mut self,
        template: Option<waku_protocol::workspace::IssueTemplate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.command_palette.issue_target.clone() else {
            return;
        };
        let repo = self
            .command_palette
            .issue_repo
            .as_ref()
            .and_then(|(repo, _)| repo.clone());
        self.open_issue_dialog(target, repo, template, window, cx);
    }

    /// A YAML form template's only path — `gh` cannot render GitHub's form
    /// schema — is `issues/new?template=` on the repo's host.
    fn issue_template_web_url(
        &self,
        template: &waku_protocol::workspace::IssueTemplate,
    ) -> Option<String> {
        let repo = self.command_palette.issue_repo.as_ref()?.0.as_ref()?;
        Some(format!(
            "{}/issues/new?template={}",
            repo.web_url.trim_end_matches('/'),
            template.filename
        ))
    }

    pub(super) fn dismiss_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.command_palette.view {
            CommandPaletteView::WorktreeProjects
            | CommandPaletteView::WorktreeSearch
            | CommandPaletteView::WorktreeTasks => self.back_worktree_search(cx),
            CommandPaletteView::Commands if self.command_palette.explicit_history => {
                self.set_palette_history(false, cx)
            }
            CommandPaletteView::Commands => self.close_command_palette(window, cx),
            CommandPaletteView::Resume => self.leave_command_palette_resume_view(cx),
            CommandPaletteView::ResumeProviders => {
                self.leave_command_palette_resume_provider_view(cx)
            }
            CommandPaletteView::RunScriptProjects => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::CustomScript | CommandPaletteView::RunScriptWorktrees => {
                match self.command_palette.run_script_project {
                    Some(project_id) => {
                        self.open_command_palette_run_scripts_view(project_id, window, cx)
                    }
                    None => self.leave_command_palette_drill_in_view(cx),
                }
            }
            // Esc on the scripts step backs up to the project step.
            CommandPaletteView::RunScripts => {
                self.open_command_palette_run_script_projects_view(cx)
            }
            CommandPaletteView::RemoveProject => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::FocusProject | CommandPaletteView::Unarchive => {
                self.leave_command_palette_drill_in_view(cx);
            }
            CommandPaletteView::ShareFileFriends
            | CommandPaletteView::SyncProjects(_)
            | CommandPaletteView::SyncTargets(_, _)
            | CommandPaletteView::ShareProjects => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::ShareProjectFriends(_) => {
                self.open_command_palette_friends_view(CommandPaletteView::ShareProjects, cx)
            }
            CommandPaletteView::NewTaskIn => self.leave_command_palette_new_task_view(cx),
            CommandPaletteView::IssueProjects => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::BackupProjects => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::BackupRemotes => self.open_backup_projects(cx),
            CommandPaletteView::BackupBranch => {
                self.set_backup_view(CommandPaletteView::BackupRemotes, cx);
            }
            CommandPaletteView::SyncBranchProjects => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::CodeBlockProjects => self.leave_command_palette_drill_in_view(cx),
            // Esc on the templates step backs up to the project step —
            // also the way to override an inferred repository.
            CommandPaletteView::IssueTemplates => self.open_command_palette_issue_projects_view(cx),
            CommandPaletteView::RebaseBase => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::SavePrompt => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::RecentPrompts => self.leave_command_palette_drill_in_view(cx),
            CommandPaletteView::EmployeeChats => self.leave_command_palette_drill_in_view(cx),
        }
    }

    fn show_palette_commands(&mut self, cx: &mut Context<Self>) -> String {
        self.command_palette.view = CommandPaletteView::Commands;
        let placeholder = self.command_palette_placeholder();
        let query = std::mem::take(&mut self.command_palette.commands_query);
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
            if query.is_empty() {
                input.clear(cx);
            } else {
                input.set_content(query.clone(), cx);
            }
        });
        query
    }

    fn command_palette_placeholder(&self) -> String {
        match self.command_palette.view {
            CommandPaletteView::WorktreeProjects
            | CommandPaletteView::WorktreeSearch
            | CommandPaletteView::WorktreeTasks => self.worktree_search_placeholder(),
            CommandPaletteView::Commands => tr!("command_palette.placeholder"),
            CommandPaletteView::Resume => tr!("command_palette.resume_placeholder"),
            CommandPaletteView::ResumeProviders => {
                tr!("command_palette.resume_provider_placeholder")
            }
            CommandPaletteView::RunScriptProjects => {
                if self.qa_project_picker.is_some() {
                    tr!("qa.choose_project")
                } else {
                    tr!("command_palette.run_script_project_placeholder")
                }
            }
            CommandPaletteView::CustomScript => tr!("command_palette.custom_script_placeholder"),
            CommandPaletteView::RunScripts => tr!("command_palette.run_script_placeholder"),
            CommandPaletteView::RunScriptWorktrees => {
                tr!("command_palette.run_script_worktree_placeholder")
            }
            CommandPaletteView::RemoveProject => tr!("command_palette.remove_project_placeholder"),
            CommandPaletteView::FocusProject => tr!("command_palette.focus_project_placeholder"),
            CommandPaletteView::Unarchive => tr!("command_palette.unarchive_placeholder"),
            CommandPaletteView::SyncProjects(_) => tr!("command_palette.share_project_placeholder"),
            CommandPaletteView::SyncTargets(_, true) => {
                tr!("command_palette.share_friend_placeholder")
            }
            CommandPaletteView::SyncTargets(_, false) => {
                tr!("command_palette.sync_host_placeholder")
            }
            CommandPaletteView::ShareProjects => tr!("command_palette.share_project_placeholder"),
            CommandPaletteView::ShareFileFriends | CommandPaletteView::ShareProjectFriends(_) => {
                tr!("command_palette.share_friend_placeholder")
            }
            CommandPaletteView::NewTaskIn => tr!("command_palette.new_task_in_placeholder"),
            CommandPaletteView::IssueProjects => {
                tr!("command_palette.issue_project_placeholder")
            }
            CommandPaletteView::BackupProjects
            | CommandPaletteView::BackupRemotes
            | CommandPaletteView::BackupBranch => self.command_palette.view.backup_placeholder(),
            CommandPaletteView::SyncBranchProjects => {
                tr!("command_palette.sync_branch_project_placeholder")
            }
            CommandPaletteView::CodeBlockProjects => {
                tr!("command_palette.code_block_project_placeholder")
            }
            CommandPaletteView::IssueTemplates => {
                tr!("command_palette.issue_template_placeholder")
            }
            CommandPaletteView::RebaseBase => {
                match self
                    .command_palette
                    .rebase_base
                    .as_ref()
                    .and_then(|picker| picker.current_base.as_deref())
                {
                    Some(base) => {
                        tr!(
                            "command_palette.rebase_base_placeholder",
                            base = base.to_owned()
                        )
                    }
                    None => tr!("command_palette.rebase_base_placeholder_unknown"),
                }
            }
            CommandPaletteView::SavePrompt => tr!("command_palette.save_prompt_placeholder"),
            CommandPaletteView::RecentPrompts => tr!("recent_prompts.menu_header"),
            CommandPaletteView::EmployeeChats => {
                tr!("command_palette.employee_search_placeholder")
            }
        }
    }

    pub(super) fn refresh_command_palette_localized_text(&mut self, cx: &mut Context<Self>) {
        let placeholder = self.command_palette_placeholder();
        self.command_palette.search.update(cx, |input, cx| {
            input.set_accessibility_label(tr!("a11y.command_palette"), cx);
            input.set_placeholder(placeholder, cx);
        });
        if self.command_palette.open {
            let query = self.command_palette.search.read(cx).content().to_owned();
            self.refresh_command_palette_results(&query, true, cx);
        }
    }

    fn set_palette_history(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.command_palette.view != CommandPaletteView::Commands {
            return;
        }
        let query = self.command_palette.search.read(cx).content().to_owned();
        if enabled
            && crate::persistence::parse_session_message_search(&query)
                .text
                .trim()
                .is_empty()
        {
            return;
        }
        self.command_palette.explicit_history = enabled;
        self.refresh_command_palette_results(&query, false, cx);
        cx.notify();
    }

    pub(super) fn command_palette_query_edited(&mut self, query: &str, cx: &mut Context<Self>) {
        if !self.command_palette.open {
            return;
        }
        if self.command_palette.view == CommandPaletteView::EmployeeChats {
            // Every keystroke re-issues the daemon lookup behind the
            // debounce; the last landed hits stay listed until it replies.
            self.schedule_employee_chat_search(query, cx);
            self.refresh_command_palette_results(query, false, cx);
            cx.notify();
            return;
        }
        self.refresh_command_palette_results(query, false, cx);
        cx.notify();
    }

    fn update_command_palette_message_search(
        &mut self,
        query: Option<&str>,
        candidates: &[CommandPaletteItem],
        sidebar_sessions: &HashSet<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette.active_message_query.as_deref() == query {
            return;
        }
        self.command_palette.active_message_query = query.map(str::to_owned);
        self.command_palette.message_search_error = None;
        let Some(query) = query.map(str::to_owned) else {
            self.command_palette.message_matches_query = None;
            self.command_palette.message_matches.clear();
            self.command_palette.message_search_pending = false;
            return;
        };
        let fetch = match self.command_palette.message_searches.read(&query) {
            Query::Ready(matches) => {
                self.command_palette.message_matches_query = Some(query.clone());
                self.command_palette.message_matches = matches
                    .iter()
                    .cloned()
                    .map(|matched| (matched.session_id, matched))
                    .collect();
                self.command_palette.message_search_pending = false;
                None
            }
            Query::Pending => {
                self.command_palette.message_search_pending = true;
                None
            }
            Query::Missing(token) => {
                self.command_palette.message_search_pending = true;
                Some(token)
            }
        };
        let Some(token) = fetch else {
            return;
        };
        let session_ids = candidates
            .iter()
            .filter_map(|item| match item.action {
                PaletteAction::SelectTask(id) => Some(id),
                _ => None,
            })
            .collect();
        let focus_generation = self.command_palette.focus_generation;
        let (updates_tx, updates_rx) = smol::channel::unbounded();
        let search = self.store.session_message_search_with_priority(
            query.clone(),
            MESSAGE_SEARCH_LIMIT,
            crate::persistence::SessionMessageSearchScope::Active,
            Some(session_ids),
            sidebar_sessions.clone(),
            move |update| {
                let _ = updates_tx.try_send(update);
            },
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(MESSAGE_SEARCH_DEBOUNCE)
                .await;
            let current = this
                .update(cx, |this, _| {
                    this.command_palette.open
                        && this.command_palette.focus_generation == focus_generation
                        && this.command_palette.view == CommandPaletteView::Commands
                        && this.command_palette.active_message_query.as_deref()
                            == Some(query.as_str())
                })
                .unwrap_or(false);
            if !current {
                let _ = this.update(cx, |this, _| {
                    this.command_palette.message_searches.abandon(token)
                });
                return;
            }

            let search_task = cx.background_executor().spawn(async move {
                // Progress carries failures separately; never turn an error into
                // a successful, cacheable empty result.
                let _ = search();
            });
            while let Ok(update) = updates_rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if update.pending == 0 {
                        if update.failed == 0 {
                            if !this
                                .command_palette
                                .message_searches
                                .fulfill(token.clone(), update.matches.clone())
                            {
                                return;
                            }
                        } else {
                            this.command_palette.message_searches.abandon(token.clone());
                        }
                    }
                    if !this.command_palette.open
                        || this.command_palette.focus_generation != focus_generation
                        || this.command_palette.view != CommandPaletteView::Commands
                        || this.command_palette.active_message_query.as_deref()
                            != Some(query.as_str())
                    {
                        return;
                    }
                    this.command_palette.message_matches_query = Some(query.clone());
                    this.command_palette.message_matches = update
                        .matches
                        .into_iter()
                        .map(|matched| (matched.session_id, matched))
                        .collect();
                    this.command_palette.message_search_pending = update.pending > 0;
                    this.command_palette.message_search_error = (update.failed > 0).then(|| {
                        tr!(if update.failed == update.total {
                            "command_palette.transcript_search_failed"
                        } else {
                            "command_palette.transcript_search_incomplete"
                        })
                    });
                    this.refresh_command_palette_results(&query, true, cx);
                    cx.notify();
                });
            }
            search_task.await;
        })
        .detach();
    }

    fn copy_workspace_branch_name(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(waku_client::WorkspaceOperation::InspectBranchMetadata {
                        cwd: workspace,
                        identity_only: true,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(waku_client::WorkspaceResult::BranchMetadata {
                        snapshot: Some(snapshot),
                    }) => {
                        if let Some(name) = snapshot.current {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(name));
                            this.show_toast(tr!("common.copied"));
                        } else {
                            this.show_toast(tr!("branches.detached_head"));
                        }
                    }
                    Ok(_) => this.show_toast(tr!("git_panel.not_a_repository")),
                    Err(error) => this.show_toast(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Resolve only the visible surface's context; a terminal must never
    /// fall back to a remembered task when its cwd is unavailable.
    fn command_palette_git_workspace(&self, cx: &App) -> Option<PathBuf> {
        if self.big_picture.is_open() {
            return self.workspace_subject_path();
        }
        if let Some(id) = self.standalone_git_panel_terminal() {
            return self.terminal_cwd(id, cx);
        }
        match self.main_screen(self.live_deliverable_page().is_some()) {
            render::MainScreen::Terminal(id) => self.terminal_cwd(id, cx),
            render::MainScreen::Session
            | render::MainScreen::GitCommitOverview
            | render::MainScreen::Deliverable
            | render::MainScreen::VoiceScratchpad => self.workspace_subject_path(),
            render::MainScreen::Projects => self
                .projects_page
                .and_then(|id| self.state.projects.iter().find(|project| project.id == id))
                .filter(|project| !project.is_projectless())
                .map(|project| project.path.clone()),
            _ => self
                .focused_project_id()
                .and_then(|id| self.state.projects.iter().find(|project| project.id == id))
                .or_else(|| self.selected_project())
                .filter(|project| !project.is_projectless())
                .map(|project| project.path.clone()),
        }
    }

    fn command_palette_commands(
        &self,
        searching: bool,
        updater_available: bool,
        cx: &App,
    ) -> Vec<CommandPaletteItem> {
        let display_section = |suggested| {
            if searching {
                PaletteSection::Commands
            } else {
                suggested
            }
        };
        let mut order = 0usize;
        let mut next = || {
            let current = order;
            order += 1;
            current
        };
        let mut commands = vec![
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.sync_to_host"),
                "icons/git-branch.svg",
                None,
                PaletteAction::SyncTo(false),
                "sync push pull remote host origin project",
                next(),
            ),
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.sync_to_friend"),
                "icons/git-branch.svg",
                None,
                PaletteAction::SyncTo(true),
                "sync friend pairing iroh project origin",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("qa.start_action"),
                "icons/git-branch.svg",
                None,
                PaletteAction::StartQa,
                "qa review test dev server isolated worktree resume",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Commands),
                tr!("qa.edit_action"),
                "icons/settings.svg",
                None,
                PaletteAction::EditQaSetup,
                "qa setup install command development server branch",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_task"),
                "icons/pencil.svg",
                Some(ShortcutHint::action(&NewSession).shadowed_by(&SwitchProjectForward)),
                PaletteAction::NewTask,
                "new task session chat conversation start",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_task_in"),
                "icons/folder-search.svg",
                Some(ShortcutHint::action(&NewTaskIn)),
                PaletteAction::NewTaskIn,
                "new task in directory folder temporary project search",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_terminal_in"),
                "icons/terminal-square.svg",
                None,
                PaletteAction::NewTerminalIn,
                "new terminal in project directory shell console floating",
                next(),
            ),
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.close_idle_terminals"),
                "icons/terminal-square.svg",
                None,
                PaletteAction::CloseIdleTerminals,
                "close idle terminals shell console cleanup",
                next(),
            ),
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("terminal.split_right"),
                "icons/split.svg",
                Some(ShortcutHint::action(&SplitTerminal)),
                PaletteAction::SplitTerminalRight,
                "split terminal right horizontal pane shell console",
                next(),
            ),
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("terminal.split_down"),
                "icons/split-down.svg",
                Some(ShortcutHint::action(&SplitTerminalDown)),
                PaletteAction::SplitTerminalDown,
                "split terminal down vertical pane shell console",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_incognito_task"),
                "icons/ghost.svg",
                None,
                PaletteAction::NewIncognitoTask,
                "new incognito task session chat private ephemeral off the record no memory",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_incognito_task_in"),
                "icons/ghost.svg",
                None,
                PaletteAction::NewIncognitoTaskIn,
                "new incognito task in directory folder private ephemeral",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.resume"),
                "icons/rotate-cw.svg",
                Some(ShortcutHint::action(&crate::OpenResumePicker)),
                PaletteAction::Resume,
                "resume continue restore import external terminal cli session conversation",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.open_project"),
                "icons/folder.svg",
                Some(ShortcutHint::action(&NewProject)),
                PaletteAction::OpenProject,
                "open add folder project workspace repository repo",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.search_worktrees"),
                "icons/folder.svg",
                None,
                PaletteAction::SearchWorktrees,
                "search find browse worktrees branches checkout task",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.run_script"),
                "icons/terminal.svg",
                Some(ShortcutHint::action(&RunProjectScript)),
                PaletteAction::OpenRunScript,
                "run project script npm make just package makefile build dev test target recipe",
                next(),
            ),
            CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_github_issue"),
                "icons/circle-dot.svg",
                None,
                PaletteAction::CreateGitHubIssue,
                "new create file github issue bug report ticket template",
                next(),
            ),
        ];

        commands.push(CommandPaletteItem::command(
            display_section(PaletteSection::Suggested),
            tr!("command_palette.unarchive"),
            "icons/archive.svg",
            Some(ShortcutHint::action(&crate::OpenUnarchive)),
            PaletteAction::OpenUnarchive,
            "unarchive restore archived chats tasks sessions conversations",
            next(),
        ));

        if self.boss_chat_key().is_some() {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.clear_boss_tasks"),
                "icons/archive.svg",
                None,
                PaletteAction::ClearBossTasks,
                "boss clear finished tasks archive completed cancelled",
                next(),
            ));
        }

        // The toast's Undo survives dismissal here: the most recent archive
        // — a batch counts as one — stays restorable until it's used or the
        // app restarts.
        let undoable_archive =
            still_archived_sessions(&self.state.sessions, &self.undoable_archive);
        if !undoable_archive.is_empty() || self.sidebar_archive_available() {
            let mut item = CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.undo_archive"),
                "icons/archive.svg",
                None,
                PaletteAction::UndoArchive,
                "undo last archive restore unarchive task session bring back",
                next(),
            );
            item.detail = match undoable_archive.as_slice() {
                [session_id] => self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == *session_id)
                    .map(|session| session.display_title().to_owned()),
                many => Some(tr!(
                    "command_palette.undo_archive_count",
                    count = many.len()
                )),
            };
            commands.push(item);
        }

        if !self.state.friends_enabled {
            commands.retain(|item| item.action != PaletteAction::SyncTo(true));
        }
        if self.state.friends_enabled {
            commands.extend([
                CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.add_friend"),
                    "icons/plus.svg",
                    None,
                    PaletteAction::AddFriend,
                    "add invite friend connection code request",
                    next(),
                ),
                CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.copy_friend_code"),
                    "icons/copy.svg",
                    None,
                    PaletteAction::CopyFriendCode,
                    "copy my friend code invite connection share",
                    next(),
                ),
                CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.share_file_or_folder"),
                    "icons/file.svg",
                    None,
                    PaletteAction::ShareFileOrFolder,
                    "share send file folder directory to friend transfer",
                    next(),
                ),
                CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.share_project"),
                    "icons/folder.svg",
                    None,
                    PaletteAction::ShareProject,
                    "share project repository repo with friend git",
                    next(),
                ),
                CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.manage_friends"),
                    "icons/settings.svg",
                    None,
                    PaletteAction::OpenSettings(SettingsPage::Friends),
                    "friends requests transfers sharing sync manage settings",
                    next(),
                ),
            ]);
            if self.friends_state.friend_code.is_empty() {
                commands.retain(|item| item.action != PaletteAction::CopyFriendCode);
            }
        }

        if self
            .state
            .sessions
            .iter()
            .any(|session| self.session_reclaimable(session))
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.reclaim_space"),
                "icons/container.svg",
                None,
                PaletteAction::ReclaimSpace,
                "reclaim disk space free storage clean purge delete worktree node_modules target build artifacts dependencies",
                next(),
            ));
        }

        // Employees only exist under the Boss experiment; a `0`-day window
        // is the setting's off position and hides the command outright.
        if self.state.boss_experiment_enabled && self.state.employee_chat_search_days > 0 {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.search_employee_chats"),
                "icons/bot.svg",
                None,
                PaletteAction::OpenEmployeeChats,
                "search employee chats history find messages conversations archived recent",
                next(),
            ));
        }

        if self
            .state
            .projects
            .iter()
            .any(|project| !project.is_projectless())
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.remove_project"),
                "icons/trash.svg",
                None,
                PaletteAction::OpenRemoveProject,
                "remove delete project workspace repository repo folder",
                next(),
            ));
        }

        let can_choose_model = self
            .selected_session()
            .is_some_and(|session| session.can_choose_model(session.provider));
        if can_choose_model {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.choose_model"),
                "icons/bot.svg",
                Some(ShortcutHint::action(&ToggleModelPicker)),
                PaletteAction::ChooseModel,
                "choose change select model provider agent",
                next(),
            ));
        }

        // Same gate as the "Work in" chip: an unstarted draft in a real
        // project is the only session whose workspace can still flip.
        let can_toggle_workspace = self
            .selected_session()
            .is_some_and(|session| !session.has_started() && !session.is_busy())
            && self
                .selected_project()
                .is_some_and(|project| !project.is_projectless());
        if can_toggle_workspace {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("menu.toggle_workspace"),
                "icons/fork.svg",
                Some(ShortcutHint::action(&ToggleWorkspace)),
                PaletteAction::ToggleWorkspace,
                "toggle switch workspace worktree local checkout draft",
                next(),
            ));
        }
        if self
            .selected_session()
            .is_some_and(|session| self.can_move_session_to_worktree(session.id))
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("session.move_to_worktree"),
                "icons/fork.svg",
                None,
                PaletteAction::MoveToWorktree,
                "move transfer worktree workspace checkout task",
                next(),
            ));
        }
        if let Some(worktree_name) =
            self.selected_session()
                .and_then(|session| match &session.workspace {
                    SessionWorkspace::Worktree { name, .. } if session.has_started() => {
                        Some(name.clone())
                    }
                    _ => None,
                })
        {
            let mut item = CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_task_in_same_worktree"),
                "icons/fork.svg",
                None,
                PaletteAction::NewTaskInSameWorktree,
                "new task session chat worktree same current shared checkout branch",
                next(),
            );
            item.detail = Some(format!("#{worktree_name}"));
            commands.push(item);
            let mut incognito_item = CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.new_incognito_task_in_same_worktree"),
                "icons/ghost.svg",
                None,
                PaletteAction::NewIncognitoTaskInSameWorktree,
                "new incognito task worktree same current shared checkout private ephemeral",
                next(),
            );
            incognito_item.detail = Some(format!("#{worktree_name}"));
            commands.push(incognito_item);
        }

        if let Some(workspace) = self.command_palette_git_workspace(cx)
            && !self.workspace_path_confirmed_non_git(&workspace)
        {
            let mut item = CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.copy_branch_name"),
                "icons/copy.svg",
                None,
                PaletteAction::CopyBranchName(workspace.clone()),
                "git branch name clipboard",
                next(),
            );
            item.detail = Some(workspace.display().to_string());
            commands.push(item);
        }
        if self.state.git_panel_enabled
            && self.git_panel_owner_allowed()
            && !self.big_picture.is_open()
            && self.resolve_git_panel_workspace(cx).is_some()
        {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.search_commits"),
                "icons/search.svg",
                None,
                PaletteAction::GitHistory(None),
                "git log history author hash sha",
                next(),
            ));
            if self.right_panel_content_visible()
                && let Some(path) = self.visible_right_panel_file_path()
            {
                let mut item = CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.file_history"),
                    "icons/git-branch.svg",
                    None,
                    PaletteAction::GitHistory(Some(path.clone())),
                    "git log file history changes",
                    next(),
                );
                item.detail = Some(path);
                commands.push(item);
            }
        }
        if self.git_commit_overview_visible()
            && let Some(diff) = self.git_panel_commit_diff.as_ref()
            && self
                .git_panel
                .as_ref()
                .is_some_and(|panel| panel.workspace == diff.workspace)
            && let Some(base) = self
                .git_panel_origin()
                .and_then(branches::github_remote_base)
        {
            let mut item = CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.copy_commit_link"),
                "icons/copy.svg",
                None,
                PaletteAction::CopyCommitLink(format!("{base}/commit/{}", diff.sha)),
                "git github url clipboard",
                next(),
            );
            item.detail = Some(diff.subject.clone());
            commands.push(item);
        }

        if self.git_panel_operation.is_none() && self.commit_operation.is_none() {
            if let Some(workspace) = self.command_palette_git_workspace(cx) {
                for (label, icon, action, keywords) in [
                    (
                        tr!("command_palette.git_commit"),
                        "icons/git-branch.svg",
                        PaletteAction::GitCommit(workspace.clone()),
                        "git commit changes message staged",
                    ),
                    (
                        tr!("command_palette.git_push"),
                        "icons/cloud-upload.svg",
                        PaletteAction::GitPush(workspace.clone()),
                        "git push publish upstream remote",
                    ),
                    (
                        tr!("command_palette.git_pull"),
                        "icons/download.svg",
                        PaletteAction::GitPull(workspace.clone()),
                        "git pull fetch fast forward upstream remote",
                    ),
                    (
                        tr!("command_palette.git_pull_rebase"),
                        "icons/git-branch.svg",
                        PaletteAction::GitPullRebase(workspace.clone()),
                        "git pull fetch rebase sync upstream remote",
                    ),
                ] {
                    let mut item = CommandPaletteItem::command(
                        PaletteSection::Commands,
                        label,
                        icon,
                        None,
                        action,
                        keywords,
                        next(),
                    );
                    item.detail = Some(workspace.display().to_string());
                    commands.push(item);
                }
            }
        }

        // Same gate as the composer's `/land`: the session the composer
        // answers to runs in a worktree — local checkouts have no base to
        // land on — and no panel operation is already running.
        if self.can_land_composer_session() {
            let mut item = CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.land_changes"),
                "icons/git-merge.svg",
                None,
                PaletteAction::LandChanges,
                "land changes commits onto base branch rebase merge integrate fast-forward worktree git",
                next(),
            );
            item.detail = self
                .composer_session()
                .and_then(|session| match &session.workspace {
                    SessionWorkspace::Worktree {
                        base_branch: Some(base),
                        ..
                    } => Some(format!("→ {base}")),
                    _ => None,
                });
            commands.push(item);

            let rebase_worktree =
                self.composer_session()
                    .and_then(|session| match &session.workspace {
                        SessionWorkspace::Worktree {
                            base_branch: Some(base),
                            ..
                        } => self
                            .workspace_path_for_session(session)
                            .map(|workspace| (workspace.to_path_buf(), base.clone())),
                        _ => None,
                    });
            if let Some((workspace, base)) = rebase_worktree {
                let mut item = CommandPaletteItem::command(
                    display_section(PaletteSection::Suggested),
                    tr!("command_palette.rebase_worktree"),
                    "icons/git-branch.svg",
                    None,
                    PaletteAction::RebaseWorktree {
                        workspace,
                        base: base.clone(),
                    },
                    "rebase worktree onto base branch replay commits git",
                    next(),
                );
                item.detail = Some(tr!("command_palette.based_on", base = base));
                commands.push(item);
            }
        }

        // Rebase is a started worktree's base change: drafts still pick
        // theirs in the branch picker, and a busy session or a sync in
        // flight must not have its history rewritten under it.
        if self.git_panel_operation.is_none()
            && self.git_panel_sync_conflict.is_none()
            && !self.branch_operation_pending
            && self.composer_session().is_some_and(|session| {
                session.has_started()
                    && !session.is_busy()
                    && matches!(&session.workspace, SessionWorkspace::Worktree { .. })
                    && self.workspace_path_for_session(session).is_some()
            })
        {
            let mut item = CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.change_base_branch"),
                "icons/git-branch.svg",
                None,
                PaletteAction::ChangeBaseBranch,
                "change base branch rebase onto worktree git history",
                next(),
            );
            item.detail = self
                .composer_session()
                .and_then(|session| match &session.workspace {
                    SessionWorkspace::Worktree {
                        base_branch: Some(base),
                        ..
                    } => Some(tr!("command_palette.based_on", base = base.clone())),
                    _ => None,
                });
            commands.push(item);
        }

        // Same reachability as ⌘S when the composer is empty or unfocused:
        // a session's workspace or selected project supplies the repository,
        // and any registered project lets the fallback picker ask for one.
        // SaveFile remains the chord's action, so the hint advertises its
        // binding alongside this direct command.
        if self.selected_workspace_path().is_some()
            || self.selected_project().is_some()
            || self
                .state
                .projects
                .iter()
                .any(|project| !project.is_projectless())
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.sync_branch"),
                "icons/git-branch.svg",
                Some(ShortcutHint::action(&SaveFile)),
                PaletteAction::SyncBranch,
                "sync branch pull rebase merge upstream tracking checkout update git",
                next(),
            ));
        }

        if self
            .state
            .projects
            .iter()
            .any(|project| !project.is_projectless() && !project.temporary)
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Commands),
                tr!("command_palette.configure_backup"),
                "icons/git-branch.svg",
                None,
                PaletteAction::OpenBackup,
                "git remote push backup merge submit project qa branch",
                next(),
            ));
        }

        // Same gate as the composer's `/compact`: the session has a compact
        // path — the reserved Waku entry or a provider-reported builtin.
        if self.composer_session().is_some_and(|session| {
            session.provider.supports_compact()
                || crate::composer_complete::has_compact_path(&self.slash_command_index)
        }) {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("commands.compact_context"),
                "icons/minimize.svg",
                None,
                PaletteAction::CompactContext,
                "compact compress context window tokens reduce shrink summarize",
                next(),
            ));
        }

        if let Some(session) = self.selected_session() {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!(if self.session_is_rushed(session.id) {
                    "command_palette.stop_rushing_current_task"
                } else {
                    "command_palette.rush_current_task"
                }),
                "icons/zap.svg",
                None,
                PaletteAction::ToggleRush(session.id),
                "rush current task fast priority attention stop disable",
                next(),
            ));
        }

        if self.state.voice_briefing_enabled {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!(if self.state.voice_briefing_autoplay {
                    "command_palette.disable_automatic_voice_briefings"
                } else {
                    "command_palette.enable_automatic_voice_briefings"
                }),
                "icons/headphones.svg",
                None,
                PaletteAction::ToggleAutomaticVoiceBriefings,
                "toggle enable disable automatic voice briefings autoplay audio speech",
                next(),
            ));
        }

        // Voice briefing commands track the selected task: cancel surfaces
        // while a pipeline is in flight, generate once a settled reply
        // exists and nothing is already running for it.
        if let Some(session_id) = self.state.selected_session {
            let in_flight = self.session_briefing_in_flight(session_id);
            if !in_flight.is_empty() {
                commands.push(CommandPaletteItem::command(
                    display_section(PaletteSection::Suggested),
                    tr!("command_palette.cancel_voice_briefing"),
                    "icons/ban.svg",
                    None,
                    PaletteAction::CancelVoiceBriefing,
                    "cancel stop voice briefing audio summary speech generation",
                    next(),
                ));
            } else if self.state.voice_briefing_enabled
                && self
                    .state
                    .inference
                    .get(&self.state.voice_briefing_provider)
                    .is_some_and(|entry| entry.credential_configured)
                && self.voice_briefing_last_reply(session_id).is_some()
            {
                commands.push(CommandPaletteItem::command(
                    display_section(PaletteSection::Suggested),
                    tr!("command_palette.generate_voice_briefing"),
                    "icons/headphones.svg",
                    None,
                    PaletteAction::GenerateVoiceBriefing,
                    "generate voice briefing audio summary speech listen read aloud last reply",
                    next(),
                ));
            }
        }

        if self
            .selected_branch_snapshot()
            .and_then(branches::github_branch_url)
            .is_some()
        {
            commands.push(CommandPaletteItem::command(
                display_section(PaletteSection::Suggested),
                tr!("command_palette.open_on_github"),
                "icons/github.svg",
                None,
                PaletteAction::OpenOnGitHub,
                "open github remote repository repo branch browser",
                next(),
            ));
        }

        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("menu.focus_composer"),
            "icons/pencil.svg",
            Some(ShortcutHint::action(&FocusComposer)),
            PaletteAction::FocusComposer,
            "focus composer prompt input message",
            next(),
        ));
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.create_draft"),
            "icons/compose.svg",
            Some(ShortcutHint::action(&crate::CreateDraft)),
            PaletteAction::CreateDraft,
            "create save draft park stash composer message text",
            next(),
        ));
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.view_drafts"),
            "icons/compose.svg",
            Some(ShortcutHint::action(&crate::ViewDrafts)),
            PaletteAction::ViewDrafts,
            "view open drafts list saved",
            next(),
        ));
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.hidden_drafts"),
            "icons/compose.svg",
            None,
            PaletteAction::HiddenDrafts,
            "view hidden drafts",
            next(),
        ));
        let can_focus_project = self.can_focus_project();
        if self.state.projects_page_enabled && can_focus_project {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.go_to_projects"),
                "icons/folder.svg",
                Some(ShortcutHint::action(&ToggleProjectsPage)),
                PaletteAction::GoToProjects,
                "go to projects project page overview browse",
                next(),
            ));
        }
        if can_focus_project {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.focus_project"),
                "icons/target.svg",
                Some(ShortcutHint::action(&crate::OpenFocusProject)),
                PaletteAction::OpenFocusProject,
                "focus project filter sidebar only tasks switch",
                next(),
            ));
            if self.focused_project_id().is_some() {
                commands.push(CommandPaletteItem::command(
                    PaletteSection::Commands,
                    tr!("command_palette.unfocus_project"),
                    "icons/target.svg",
                    Some(ShortcutHint::action(&crate::UnfocusProject)),
                    PaletteAction::UnfocusProject,
                    "unfocus project filter sidebar tasks show all projects",
                    next(),
                ));
            }
        }
        if self.state.github.inbox_enabled {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.go_to_inbox"),
                "icons/inbox.svg",
                Some(ShortcutHint::action(&ToggleInboxPage)),
                PaletteAction::GoToInbox,
                "go to inbox notifications github review queue",
                next(),
            ));
        }
        if self.state.boss_experiment_enabled {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("duo.open"),
                "icons/chat.svg",
                None,
                PaletteAction::OpenDuo,
                "duo global assistant chat speech",
                next(),
            ));
        }
        if self.state.automations_enabled {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.go_to_automations"),
                "icons/automations.svg",
                Some(ShortcutHint::action(&ToggleAutomationsPage)),
                PaletteAction::GoToAutomations,
                "go to automations scheduled tasks runs",
                next(),
            ));
        }
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.go_to_archived_chats"),
            "icons/archive.svg",
            None,
            PaletteAction::OpenSettings(SettingsPage::Archived),
            "go to archived chats archive sessions history restore",
            next(),
        ));
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.add_remote_host"),
            "icons/server.svg",
            None,
            PaletteAction::AddRemoteHost,
            "add remote host daemon ssh server connection",
            next(),
        ));
        for identifier in PaletteIdentifier::ALL {
            if identifier.value(self.selected_session()).is_some() {
                commands.push(CommandPaletteItem::command(
                    PaletteSection::Commands,
                    identifier.label(),
                    "icons/copy.svg",
                    None,
                    PaletteAction::CopyIdentifier(identifier),
                    identifier.keywords(),
                    next(),
                ));
            }
        }
        if self.usage_meter_available() {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("menu.toggle_usage_panel"),
                "icons/command.svg",
                Some(ShortcutHint::action(&ToggleUsagePanel)),
                PaletteAction::ToggleUsage,
                "toggle usage limits rate quota panel",
                next(),
            ));
        }
        if updater_available {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("menu.check_for_updates"),
                "icons/download.svg",
                None,
                PaletteAction::CheckForUpdates,
                "check for updates update version upgrade latest",
                next(),
            ));
        }
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            tr!("command_palette.collapse_sidebar_groups"),
            "icons/command.svg",
            None,
            PaletteAction::CollapseSidebarGroups,
            "collapse close fold all sidebar groups projects dates history",
            next(),
        ));
        let rows = self.sidebar_rows_cached();
        let selected = self.state.selected_session;
        let pending = self
            .pending_session_activation
            .map(|pending| pending.session_id);
        let dormant =
            sessions::dormant_session_ids(&self.state.sessions, self.state.dormant_after_days);
        if sessions::next_attention_target(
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
        )
        .is_some()
        {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.go_to_next_unread_completion"),
                "icons/corner-down-right.svg",
                Some(ShortcutHint::action(&GoToNextUnreadCompletion)),
                PaletteAction::GoToNextUnreadCompletion,
                "go to next unseen unread blocked waiting completed finished failed turn task session jump navigate",
                next(),
            ));
        }
        commands.push(CommandPaletteItem::command(
            PaletteSection::Commands,
            "Weekly insights".to_owned(),
            "icons/chart-column.svg",
            None,
            PaletteAction::WeeklyInsights,
            "weekly recap activity time statistics insights",
            next(),
        ));
        if !self.state.unseen_completions.is_empty() {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.mark_all_tasks_read"),
                "icons/check.svg",
                None,
                PaletteAction::MarkAllSessionsRead,
                "mark all tasks sessions read seen clear unseen unread completions dots inbox zero dismiss",
                next(),
            ));
        }
        if self.state.big_picture_enabled {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("shortcuts.big_picture"),
                "icons/target.svg",
                Some(ShortcutHint::action(&ToggleBigPicture)),
                PaletteAction::ToggleBigPicture,
                "big picture overview zoom out cards grid sessions glance",
                next(),
            ));
        }
        commands.extend([
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!(if self.sidebar_visible {
                    "command_palette.hide_sidebar"
                } else {
                    "command_palette.show_sidebar"
                }),
                "icons/panel-left.svg",
                Some(ShortcutHint::action(&ToggleSidebar)),
                PaletteAction::ToggleSidebar,
                "toggle show hide left sidebar history tasks",
                next(),
            ),
            CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!(if self.right_panel_visible {
                    "command_palette.hide_right_panel"
                } else {
                    "command_palette.show_right_panel"
                }),
                "icons/panel-right.svg",
                Some(ShortcutHint::action(&ToggleRightPanel)),
                PaletteAction::ToggleRightPanel,
                "toggle show hide right panel files diff terminal browser",
                next(),
            ),
        ]);
        // gpui compiles its inspector out of release builds.
        if cfg!(debug_assertions) {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.inspect_elements"),
                "icons/cursor-spark.svg",
                None,
                PaletteAction::InspectElements,
                "goddard inspect elements ui label source location identify pick hover",
                next(),
            ));
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("command_palette.inspect_colors"),
                "icons/eye.svg",
                None,
                PaletteAction::InspectColors,
                "goddard inspect colors theme token hsla pick hover",
                next(),
            ));
        }
        // GODDARD_DEV_STATE only exists when the dev watcher launched this
        // app; a release build or a bare debug binary must not offer the
        // toggle.
        if self.dev_state_path.is_some() {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!(if self.auto_restart_enabled {
                    "command_palette.disable_auto_restart"
                } else {
                    "command_palette.enable_auto_restart"
                }),
                "icons/rotate-cw.svg",
                None,
                PaletteAction::ToggleAutoRestart,
                "auto restart relaunch rebuild dev watcher toggle enable disable",
                next(),
            ));
        }

        // Same spot the Commands settings page puts its "New command" row:
        // first under the section, above the commands themselves.
        commands.push(CommandPaletteItem::command(
            PaletteSection::CustomCommands,
            tr!("command_palette.new_custom_command"),
            "icons/plus.svg",
            None,
            PaletteAction::NewCustomCommand,
            "new create add custom command terminal shell run script settings",
            next(),
        ));

        for command in &self.state.custom_commands {
            let label = command.display_name().to_owned();
            let mut detail = command
                .script
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned();
            if command.script.lines().nth(1).is_some() {
                detail.push('…');
            }
            commands.push(CommandPaletteItem {
                section: PaletteSection::CustomCommands,
                search_text: format!(
                    "{label} {} {} custom command terminal shell run script",
                    command.script,
                    command.shell.as_deref().unwrap_or_default(),
                ),
                label,
                detail: Some(detail),
                icon: PaletteIcon::Asset(crate::custom_commands::icon_path(command.icon)),
                shortcut: None,
                action: PaletteAction::RunCustomCommand(command.id),
                content_match: None,
                order: next(),
                recency: 0,
            });
        }

        // The prompt library: the same file-backed templates the composer
        // expands on `/name` submission, offered here so they're browsable
        // and insertable without memorizing names.
        commands.push(CommandPaletteItem::command(
            PaletteSection::Prompts,
            tr!("command_palette.save_prompt"),
            "icons/plus.svg",
            None,
            PaletteAction::OpenSavePrompt,
            "save create add prompt template composer draft reusable",
            next(),
        ));
        if !self.state.recent_prompts.is_empty() {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Prompts,
                tr!("recent_prompts.action"),
                "icons/rotate-ccw.svg",
                None,
                PaletteAction::OpenRecentPrompts,
                "restore recent prompt submitted history composer",
                next(),
            ));
        }
        if self
            .composer_session()
            .is_some_and(|session| session.has_started() && !session.is_side_chat())
        {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Prompts,
                tr!("shortcuts.double_check"),
                "icons/chat.svg",
                Some(ShortcutHint::action(&crate::DoubleCheck)),
                PaletteAction::DoubleCheck,
                "challenge critique debate second opinion double check agent",
                next(),
            ));
        }
        commands.push(CommandPaletteItem::command(
            PaletteSection::Prompts,
            tr!("command_palette.open_prompts_folder"),
            "icons/folder-open.svg",
            None,
            PaletteAction::RevealPromptTemplates,
            "open reveal prompts templates folder commands files edit",
            next(),
        ));
        for command in self
            .slash_command_index
            .iter()
            .filter(|command| command.template.is_some())
        {
            let mut detail = command.scope.label();
            if !command.description.is_empty() {
                detail = format!("{detail} · {}", command.description);
            }
            if let Some(hint) = &command.argument_hint {
                detail = format!("{detail} · {hint}");
            }
            commands.push(CommandPaletteItem {
                section: PaletteSection::Prompts,
                label: format!("/{}", command.name),
                detail: Some(detail),
                icon: PaletteIcon::Asset("icons/slash.svg"),
                shortcut: None,
                action: PaletteAction::InsertPromptTemplate(command.clone()),
                content_match: None,
                search_text: format!(
                    "/{} {} {} prompt template slash saved reusable",
                    command.name,
                    command.description,
                    command.scope.label()
                ),
                order: next(),
                recency: 0,
            });
        }

        for (page, label_key, icon, keywords) in [
            (
                SettingsPage::General,
                "settings.general",
                "icons/settings.svg",
                "settings preferences general local privacy updates",
            ),
            (
                SettingsPage::Boss,
                "settings.boss",
                "icons/brain.svg",
                "settings preferences boss employees planning sidebar groups avatar search",
            ),
            (
                SettingsPage::Appearance,
                "settings.appearance",
                "icons/appearance.svg",
                "settings preferences appearance theme language light dark",
            ),
            (
                SettingsPage::Keybindings,
                "keybind.title",
                "icons/keyboard.svg",
                "keybindings keyboard shortcuts hotkeys keys remap manager",
            ),
            (
                SettingsPage::Providers,
                "settings.providers",
                "icons/bot.svg",
                "settings preferences providers agents models cli",
            ),
            (
                SettingsPage::Skills,
                "settings.skills",
                "icons/package.svg",
                "settings preferences skills library create disable agent skill",
            ),
            (
                SettingsPage::Commands,
                "settings.commands",
                "icons/terminal.svg",
                "settings preferences custom commands terminal shell run script palette",
            ),
            (
                SettingsPage::Terminal,
                "settings.terminal",
                "icons/terminal-square.svg",
                "settings preferences terminal shell font size link modifier click copy select",
            ),
            (
                SettingsPage::Git,
                "settings.git",
                "icons/git-branch.svg",
                "settings preferences git worktrees branches repository checkout",
            ),
            (
                SettingsPage::Usage,
                "settings.usage",
                "icons/chart-column.svg",
                "settings preferences usage tokens cost history",
            ),
            (
                SettingsPage::Daemon,
                "settings.daemon",
                "icons/server.svg",
                "settings preferences daemon server remote web network origin token port",
            ),
            (
                SettingsPage::ComputerUse,
                "settings.computer_use",
                "icons/cursor-spark.svg",
                "settings preferences computer use accessibility screen recording",
            ),
            (
                SettingsPage::Jev,
                "settings.jev",
                "icons/provider-typesafe.svg",
                "settings preferences jev typesafe eval evaluation model auto routing router backend",
            ),
            (
                SettingsPage::Integrations,
                "settings.integrations",
                "icons/globe.svg",
                "settings integrations mcp servers tools linear github notion connect oauth",
            ),
            (
                SettingsPage::Experiments,
                "settings.experiments",
                "icons/beaker.svg",
                "settings preferences experiments experimental beta opt in unfinished preview",
            ),
            (
                SettingsPage::Diagnostics,
                "settings.diagnostics",
                "icons/gauge.svg",
                "settings preferences diagnostics errors log logs crash panic restart recovery daemon report troubleshooting",
            ),
        ] {
            if !page.is_visible_in_navigation(
                self.state.computer_use_experiment_enabled,
                self.state.friends_enabled,
                self.jev_in_use(),
                self.state.integrations_enabled,
                self.state.git_worktree_management_enabled,
                self.state.boss_experiment_enabled,
            ) {
                continue;
            }
            commands.push(CommandPaletteItem::command(
                PaletteSection::Settings,
                crate::i18n::translate(label_key),
                icon,
                (page == SettingsPage::General).then_some(ShortcutHint::action(&OpenSettings)),
                PaletteAction::OpenSettings(page),
                keywords,
                next(),
            ));
        }
        if searching {
            for &(page, titles) in settings::SETTINGS_SEARCH_TITLES {
                if !page.is_visible_in_navigation(
                    self.state.computer_use_experiment_enabled,
                    self.state.friends_enabled,
                    self.jev_in_use(),
                    self.state.integrations_enabled,
                    self.state.git_worktree_management_enabled,
                    self.state.boss_experiment_enabled,
                ) {
                    continue;
                }
                let Some(group) = commands
                    .iter()
                    .find(|item| item.action == PaletteAction::OpenSettings(page))
                else {
                    continue;
                };
                let group_label = group.label.clone();
                let icon = group.icon.clone();
                for &title in titles {
                    let available = match title {
                        "settings.automatic_updates"
                        | "settings.check_for_updates"
                        | "settings.update_channel" => updater_available,
                        "settings.composer_dictation" if page == SettingsPage::General => {
                            self.state.composer_dictation_experiment_enabled
                                && cfg!(all(target_os = "macos", target_arch = "aarch64"))
                        }
                        "settings.three_finger_swipe_navigation"
                        | "settings.sidebar_transparency"
                        | "settings.sidebar_transparency_amount" => cfg!(target_os = "macos"),
                        "settings.sidebar_draft_preview_color" => {
                            self.state.sidebar_composer_drafts
                        }
                        "boss.avatar_style"
                        | "boss.employee_groups"
                        | "experiments.employee_search_window" => {
                            self.state.boss_experiment_enabled
                        }
                        "daemon.new_task_environment" => self.state.sandbox_experiment_enabled,
                        "daemon.external_title" => self.daemon.is_externally_managed(),
                        "daemon.expose_title"
                        | "daemon.connection_title"
                        | "daemon.port"
                        | "daemon.allowed_origins"
                        | "daemon.credentials_title"
                        | "daemon.websocket_url"
                        | "daemon.token"
                        | "daemon.qr_code" => !self.daemon.is_externally_managed(),
                        "computer_use.macos_access"
                        | "computer_use.screen_recording"
                        | "computer_use.accessibility" => cfg!(target_os = "macos"),
                        "computer_use.desktop_access" => !cfg!(target_os = "macos"),
                        _ => true,
                    };
                    if !available {
                        continue;
                    }
                    let label = if title == "settings.terminal_mouse_mode_click" {
                        tr!(
                            "settings.terminal_mouse_mode_click",
                            modifier = crate::platform::primary_shortcut("⌘", "Ctrl")
                        )
                    } else {
                        crate::i18n::translate(title)
                    };
                    let mut item = CommandPaletteItem::command(
                        PaletteSection::Settings,
                        label.clone(),
                        "icons/settings.svg",
                        None,
                        PaletteAction::FindSetting(page, label),
                        "settings preferences",
                        next(),
                    );
                    item.search_text.push(' ');
                    item.search_text.push_str(&group_label);
                    item.detail = Some(group_label.clone());
                    item.icon = icon.clone();
                    commands.push(item);
                }
            }
        }
        if !self.resume_available() {
            commands.retain(|item| item.action != PaletteAction::Resume);
        }
        if !self.state.qa_sessions_enabled {
            commands.retain(|item| {
                item.action != PaletteAction::StartQa && item.action != PaletteAction::EditQaSetup
            });
        }
        if let Some(id) = self.command_palette.focused_terminal {
            commands.push(CommandPaletteItem::command(
                PaletteSection::Commands,
                tr!("terminal.copy_scrollback"),
                "icons/copy.svg",
                None,
                PaletteAction::CopyTerminalScrollback(id),
                "terminal copy scrollback history output clipboard text",
                next(),
            ));
            for (target, label, keywords) in [
                (
                    terminals::TerminalCheckoutTarget::Primary,
                    tr!("terminal.go_to_primary_checkout"),
                    "terminal cd git repository root primary checkout",
                ),
                (
                    terminals::TerminalCheckoutTarget::Previous,
                    tr!("terminal.go_to_previous_worktree"),
                    "terminal cd previous last worktree checkout back",
                ),
                (
                    terminals::TerminalCheckoutTarget::DefaultBranch,
                    tr!("terminal.go_to_default_checkout"),
                    "terminal cd default branch main master checkout worktree",
                ),
            ] {
                commands.push(CommandPaletteItem::command(
                    PaletteSection::Commands,
                    label,
                    "icons/terminal-square.svg",
                    None,
                    PaletteAction::NavigateTerminal(id, target),
                    keywords,
                    next(),
                ));
            }
        }
        commands
    }

    /// Whether any provider could offer a resumable session — enabled,
    /// catalog-capable, and detected with a binary by the daemon's provider
    /// probe.
    fn resume_available(&self) -> bool {
        ProviderKind::ALL.iter().any(|provider| {
            provider.supports_session_catalog()
                && !self.state.disabled_providers.contains(provider)
                && self
                    .provider_probe(*provider)
                    .is_some_and(|probe| probe.installed)
        })
    }

    fn command_palette_task_candidates(
        &self,
        search: &crate::persistence::SessionMessageSearchQuery,
    ) -> Vec<CommandPaletteItem> {
        let unarchive = self.command_palette.view == CommandPaletteView::Unarchive;
        let projects = self
            .state
            .projects
            .iter()
            .map(|project| {
                (
                    project.id,
                    (
                        project.display_name(),
                        project.path.to_string_lossy().into_owned(),
                    ),
                )
            })
            .collect::<HashMap<_, _>>();
        // The same `field:value` filters the daemon applies to transcript
        // hits narrow the candidate rows here — a `project:`/`status:` query
        // must not resurrect a filtered-out task through its title.
        let project_ids: Option<HashSet<Uuid>> = (!search.projects.is_empty()).then(|| {
            search
                .projects
                .iter()
                .filter_map(|value| {
                    crate::persistence::resolve_named_search_project(&self.state.projects, value)
                })
                .collect()
        });
        let scope = search
            .scope
            .unwrap_or(crate::persistence::SessionMessageSearchScope::Active);
        self.state
            .sessions
            .iter()
            .filter(|session| {
                session.has_started()
                    && !session.boss_managed
                    && !session.is_side_chat()
                    // A focused project scopes the palette's task results to
                    // it — the sidebar already shows nothing else.
                    && (unarchive
                        || self
                            .focused_project_id()
                            .is_none_or(|focused| session.project_id == focused))
                    && match scope {
                        crate::persistence::SessionMessageSearchScope::Active => {
                            session.archived_at.is_none()
                        }
                        crate::persistence::SessionMessageSearchScope::Archived => {
                            session.archived_at.is_some()
                        }
                        crate::persistence::SessionMessageSearchScope::Any => true,
                    }
                    && project_ids
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&session.project_id))
                    && (search.statuses.is_empty()
                        || search.statuses.contains(&session.status))
            })
            .enumerate()
            .map(|(order, session)| {
                let (project, project_path) = projects
                    .get(&session.project_id)
                    .cloned()
                    .unwrap_or_else(|| (tr!("project.no_project_name"), String::new()));
                let (workspace_path, workspace_label, branch) = match &session.workspace {
                    SessionWorkspace::Local => (String::new(), None, None),
                    SessionWorkspace::NewWorktree { base_branch } => {
                        (String::new(), base_branch.as_deref(), None)
                    }
                    SessionWorkspace::Worktree {
                        path, name, branch, ..
                    } => (
                        path.to_string_lossy().into_owned(),
                        Some(name.as_str()),
                        branch.as_deref(),
                    ),
                };
                // Only the compact unarchive picker uses a text detail. Search
                // keeps the worktree in its index and renders the live session row.
                let detail = if unarchive {
                    let mut details = Vec::new();
                    if let Some(label) = workspace_label {
                        details.push(format!("#{label}"));
                    }
                    if session.pinned_at.is_some() {
                        details.push(tr!("sidebar.pinned"));
                    }
                    if Some(session.id) == self.state.selected_session {
                        details.push(tr!("command_palette.current"));
                    }
                    (!details.is_empty()).then(|| details.join(" · "))
                } else {
                    None
                };
                let label = session.display_title().to_owned();
                CommandPaletteItem {
                    section: PaletteSection::Tasks,
                    search_text: format!(
                        "{label} {project} {project_path} {workspace_path} {} {} {} {} {} {}",
                        workspace_label.unwrap_or_default(),
                        branch.unwrap_or_default(),
                        session.provider.short_name(),
                        session.provider.display_name(),
                        session.model.as_deref().unwrap_or_default(),
                        session.id,
                    ),
                    label,
                    detail,
                    icon: PaletteIcon::Session {
                        provider: session.provider,
                        project: SharedString::from(project),
                    },
                    shortcut: None,
                    action: PaletteAction::SelectTask(session.id),
                    content_match: None,
                    order,
                    recency: session.updated_at,
                }
            })
            .collect()
    }

    fn command_palette_resume_candidates(&self) -> Vec<CommandPaletteItem> {
        let now = unix_time();
        self.command_palette
            .provider_sessions
            .iter()
            .filter(|(_, native)| {
                !self.state.sessions.iter().any(|session| {
                    session.provider_cursor.as_ref().is_some_and(|cursor| {
                        cursor.provider() == native.provider()
                            && cursor.native_id() == native.cursor.native_id()
                    })
                })
            })
            .enumerate()
            .map(|(order, (key, native))| {
                let provider = native.provider();
                let age = super::sidebar::format_time_ago(now.saturating_sub(native.updated_at));
                let path = native.cwd.to_string_lossy();
                let host = match key {
                    waku_client::DaemonKey::Local => None,
                    waku_client::DaemonKey::Remote(host) => self
                        .remote_host_name(*host)
                        .map(|name| format!("{name} · ")),
                }
                .unwrap_or_default();
                let missing = if native.cwd_missing {
                    format!(" · {}", tr!("command_palette.resume_missing_folder"))
                } else {
                    String::new()
                };
                CommandPaletteItem {
                    section: PaletteSection::Sessions,
                    label: native.title.clone(),
                    detail: Some(format!(
                        "{}{} · {} · {age}{missing}",
                        host,
                        provider.short_name(),
                        path
                    )),
                    icon: PaletteIcon::Provider(provider),
                    shortcut: None,
                    action: PaletteAction::ResumeProviderSession(*key, native.clone()),
                    content_match: None,
                    search_text: format!(
                        "{} {} {} {} {} resume continue terminal cli session conversation",
                        native.title,
                        path,
                        provider.short_name(),
                        provider.display_name(),
                        native.cursor.native_id(),
                    ),
                    order,
                    recency: native.updated_at,
                }
            })
            .collect()
    }

    fn command_palette_resume_provider_selector(&self) -> CommandPaletteItem {
        let provider = self.command_palette.resume_provider;
        CommandPaletteItem {
            section: PaletteSection::Providers,
            label: provider.display_name().to_owned(),
            detail: Some(tr!("command_palette.change_provider")),
            icon: PaletteIcon::Provider(provider),
            shortcut: None,
            action: PaletteAction::ChooseResumeProvider,
            content_match: None,
            search_text: format!(
                "{} {} change select provider agent cli",
                provider.short_name(),
                provider.display_name()
            ),
            order: 0,
            recency: u64::MAX,
        }
    }

    fn command_palette_resume_provider_candidates(&self) -> Vec<CommandPaletteItem> {
        ProviderKind::ALL
            .into_iter()
            .filter(|provider| {
                provider.supports_session_catalog()
                    && !self.state.disabled_providers.contains(provider)
            })
            .enumerate()
            .map(|(order, provider)| CommandPaletteItem {
                section: PaletteSection::Providers,
                label: provider.display_name().to_owned(),
                detail: (provider == self.command_palette.resume_provider)
                    .then(|| tr!("command_palette.current_provider")),
                icon: PaletteIcon::Provider(provider),
                shortcut: None,
                action: PaletteAction::SelectResumeProvider(provider),
                content_match: None,
                search_text: format!(
                    "{} {} provider agent cli terminal session",
                    provider.short_name(),
                    provider.display_name()
                ),
                order,
                recency: 0,
            })
            .collect()
    }

    fn command_palette_run_script_project_candidates(&self) -> Vec<CommandPaletteItem> {
        // Scripts launch in a desktop terminal — only local-daemon projects
        // have a path it can open.
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless() && !self.is_remote_project(project.id))
            .collect::<Vec<_>>();
        let current = self
            .selected_session()
            .map(|session| session.project_id)
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        run_script::run_script_project_order(current, &recent, &projects)
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                if self.qa_project_picker == Some(false) {
                    let status = self.qa_entry_label(project_id)
                        .unwrap_or_else(|| tr!("qa.no_pending"));
                    detail = format!("{status} · {detail}");
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!("{label} {} project", project.path.to_string_lossy()),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/folder.svg"),
                    shortcut: None,
                    action: if self.qa_project_picker.is_some() {
                        PaletteAction::ChooseQaProject(project_id)
                    } else {
                        PaletteAction::ChooseRunScriptProject(project_id)
                    },
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    fn command_palette_remove_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless())
            .collect::<Vec<_>>();
        let current = self
            .selected_session()
            .map(|session| session.project_id)
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        run_script::run_script_project_order(current, &recent, &projects)
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if let waku_client::DaemonKey::Remote(host) = self.project_host(project_id)
                    && let Some(host) = self.remote_host_name(host)
                {
                    detail = format!("{detail} · {host}");
                }
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!(
                        "{label} {} project remove delete",
                        project.path.to_string_lossy()
                    ),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/trash.svg"),
                    shortcut: None,
                    action: PaletteAction::RemoveProject(project_id),
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    /// The "Focus project…" picker's projects — the same recent-usage order
    /// the other project pickers use, with the focused project marked.
    fn command_palette_focus_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless())
            .collect::<Vec<_>>();
        let current = self
            .focused_project_id()
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        run_script::run_script_project_order(current, &recent, &projects)
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if let waku_client::DaemonKey::Remote(host) = self.project_host(project_id)
                    && let Some(host) = self.remote_host_name(host)
                {
                    detail = format!("{detail} · {host}");
                }
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!(
                        "{label} {} project focus",
                        project.path.to_string_lossy()
                    ),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/target.svg"),
                    shortcut: None,
                    action: PaletteAction::ChooseFocusProject(project_id),
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    fn sync_project_to_host(&mut self, project: Uuid, host: Uuid, cx: &mut Context<Self>) {
        let Some(path) = self
            .state
            .projects
            .iter()
            .find(|item| item.id == project)
            .map(|item| item.path.clone())
        else {
            return;
        };
        let path = self
            .command_palette
            .sync_workspace
            .as_ref()
            .filter(|(id, _)| *id == project)
            .map(|(_, path)| path.clone())
            .unwrap_or(path);
        let Some(source) = self
            .daemons
            .daemon_for_project(project)
            .map(|daemon| daemon.client())
        else {
            self.show_toast(tr!("command_palette.sync_source_offline"));
            return;
        };
        let Some(target) = self
            .daemons
            .supervisor(waku_client::DaemonKey::Remote(host))
            .map(|daemon| daemon.client())
        else {
            self.show_toast(tr!("command_palette.sync_host_offline"));
            return;
        };
        self.show_toast(tr!("command_palette.sync_running"));
        cx.spawn(async move |this, cx| {
            let result: anyhow::Result<()> = cx
                .background_executor()
                .spawn(async move {
                    use waku_client::{Command, ResponsePayload};
                    let ResponsePayload::ProjectSyncInfo {
                        origin_url, branch, ..
                    } = source.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        Command::GetProjectSyncInfo {
                            project_path: path.clone(),
                        },
                    )?
                    else {
                        anyhow::bail!("unexpected project sync response");
                    };
                    target.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        Command::PullProjectSync {
                            origin_url: origin_url.clone(),
                            branch: branch.clone(),
                            check_only: true,
                        },
                    )?;
                    source.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        Command::PushProjectSync {
                            project_path: path,
                            origin_url: origin_url.clone(),
                            branch: branch.clone(),
                        },
                    )?;
                    target
                        .request(
                            Uuid::nil(),
                            Uuid::nil(),
                            Command::PullProjectSync {
                                origin_url,
                                branch,
                                check_only: false,
                            },
                        )
                        .map_err(|error| {
                            anyhow::anyhow!(
                                "push to origin succeeded, but remote pull failed: {error:#}"
                            )
                        })?;
                    Ok(())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.show_success_toast(tr!("command_palette.sync_complete")),
                    Err(error) => this.show_toast(tr!(
                        "command_palette.sync_failed",
                        error = format!("{error:#}")
                    )),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn command_palette_share_candidates(&self) -> Vec<CommandPaletteItem> {
        match self.command_palette.view {
            CommandPaletteView::SyncTargets(project, friend) => {
                if friend {
                    self.friends_state
                        .friends
                        .iter()
                        .enumerate()
                        .map(|(order, friend)| {
                            CommandPaletteItem::command(
                                PaletteSection::Commands,
                                friends::friend_display_name(friend).to_owned(),
                                "icons/folder.svg",
                                None,
                                PaletteAction::SyncToFriend(project, friend.node_id.clone()),
                                "friend sync pair",
                                order,
                            )
                        })
                        .collect()
                } else {
                    let owner = self.daemons.project_owner(project);
                    self.state
                        .remote_hosts
                        .iter()
                        .filter(|host| owner != waku_client::DaemonKey::Remote(host.id))
                        .enumerate()
                        .map(|(order, host)| {
                            CommandPaletteItem::command(
                                PaletteSection::Commands,
                                host.name.clone(),
                                "icons/folder.svg",
                                None,
                                PaletteAction::SyncToHost(project, host.id),
                                "remote host sync",
                                order,
                            )
                        })
                        .collect()
                }
            }
            CommandPaletteView::ShareProjects | CommandPaletteView::SyncProjects(_) => self
                .state
                .projects
                .iter()
                .filter(|project| !project.temporary && !project.is_projectless())
                .filter(|project| {
                    self.command_palette.view != CommandPaletteView::SyncProjects(true)
                        || !self.daemons.is_remote_project(project.id)
                })
                .enumerate()
                .map(|(order, project)| {
                    let label = project.display_name();
                    CommandPaletteItem {
                        section: PaletteSection::Projects,
                        search_text: format!(
                            "{label} {} share project repository",
                            project.path.display()
                        ),
                        label,
                        detail: Some(settings::abbreviate_home_path(
                            &project.path,
                            self.home_directory.as_deref(),
                        )),
                        icon: PaletteIcon::Asset("icons/folder.svg"),
                        shortcut: None,
                        action: match self.command_palette.view {
                            CommandPaletteView::SyncProjects(friend) => {
                                PaletteAction::ChooseSyncProject(project.id, friend)
                            }
                            _ => PaletteAction::ChooseShareProject(project.id),
                        },
                        content_match: None,
                        order,
                        recency: 0,
                    }
                })
                .collect(),
            CommandPaletteView::ShareFileFriends | CommandPaletteView::ShareProjectFriends(_) => {
                self.friends_state
                    .friends
                    .iter()
                    .filter(|friend| {
                        let CommandPaletteView::ShareProjectFriends(project_id) =
                            self.command_palette.view
                        else {
                            return true;
                        };
                        let Some(project) = self
                            .state
                            .projects
                            .iter()
                            .find(|project| project.id == project_id)
                        else {
                            return false;
                        };
                        !self.friends_state.shared_projects.iter().any(|share| {
                            share.peer_id == friend.node_id && share.repo_path == project.path
                        })
                    })
                    .enumerate()
                    .map(|(order, friend)| {
                        let label = friends::friend_display_name(friend).to_owned();
                        let action = match self.command_palette.view {
                            CommandPaletteView::ShareProjectFriends(project) => {
                                PaletteAction::ShareProjectWithFriend {
                                    project,
                                    friend: friend.node_id.clone(),
                                }
                            }
                            _ => PaletteAction::ShareFileWithFriend(friend.node_id.clone()),
                        };
                        CommandPaletteItem {
                            section: PaletteSection::Commands,
                            search_text: format!("{label} friend share send"),
                            label,
                            detail: None,
                            icon: PaletteIcon::Asset("icons/file.svg"),
                            shortcut: None,
                            action,
                            content_match: None,
                            order,
                            recency: 0,
                        }
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn refresh_command_palette_share_results(&mut self, query: &str, preserve_selection: bool) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let mut candidates = self.command_palette_share_candidates();
        if !query.trim().is_empty() {
            candidates = self.score_run_script_items(candidates, query.trim());
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    fn command_palette_run_script_candidates(&self) -> Vec<CommandPaletteItem> {
        let Some(project_id) = self.command_palette.run_script_project else {
            return Vec::new();
        };
        let mut scripts = self
            .command_palette
            .run_scripts
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        run_script::order_project_scripts(&mut scripts, |script| {
            self.state
                .recent_project_script_rank(project_id, &script.recency_key())
        });
        scripts
            .iter()
            .enumerate()
            .map(|(order, script)| CommandPaletteItem {
                section: PaletteSection::Scripts,
                label: script.name.clone(),
                detail: Some(format!(
                    "{} · {}",
                    script.source.label(),
                    script.detail_or_command()
                )),
                icon: PaletteIcon::Asset(script.source.icon()),
                shortcut: None,
                action: PaletteAction::ChooseRunScriptLocation {
                    project: project_id,
                    script: script.clone(),
                },
                content_match: None,
                search_text: format!(
                    "{} {} {} {} script run",
                    script.name,
                    script.command,
                    script.detail,
                    script.source.label()
                ),
                order,
                recency: 0,
            })
            .collect()
    }

    fn command_palette_run_script_worktree_candidates(&self) -> Vec<CommandPaletteItem> {
        let Some(project_id) = self.command_palette.run_script_project else {
            return Vec::new();
        };
        let Some(script) = self.command_palette.run_script_script.clone() else {
            return Vec::new();
        };
        self.run_script_locations(project_id)
            .into_iter()
            .enumerate()
            .map(|(order, location)| CommandPaletteItem {
                section: PaletteSection::Worktrees,
                search_text: location.search_text,
                label: location.label,
                detail: Some(location.detail),
                icon: PaletteIcon::Asset(location.icon),
                shortcut: None,
                action: PaletteAction::RunScript {
                    project: project_id,
                    script: script.clone(),
                    location: location.target,
                },
                content_match: None,
                order,
                recency: 0,
            })
            .collect()
    }

    /// The fuzzy pass the run-script steps share: score `search_text`, then
    /// order by score with listing order as the tiebreak.
    fn score_run_script_items(
        &mut self,
        candidates: Vec<CommandPaletteItem>,
        query: &str,
    ) -> Vec<CommandPaletteItem> {
        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        let mut utf32 = Vec::new();
        let mut scored = candidates
            .into_iter()
            .filter_map(|item| {
                pattern
                    .score(
                        Utf32Str::new(&item.search_text, &mut utf32),
                        &mut self.command_palette.matcher,
                    )
                    .map(|score| ScoredPaletteItem { score, item })
            })
            .collect::<Vec<_>>();
        scored.sort_by(|a, b| b.score.cmp(&a.score).then(a.item.order.cmp(&b.item.order)));
        scored.into_iter().map(|scored| scored.item).collect()
    }

    /// Keep the selection the same action occupied. On a project step the
    /// fallback is the selected task's project so Enter needs no extra
    /// step — `project_fallback` is that step's pick action; a `None`
    /// fallback selects the first row.
    fn finish_drill_in_refresh(
        &mut self,
        selected_action: Option<PaletteAction>,
        project_fallback: Option<fn(Uuid) -> PaletteAction>,
    ) {
        self.command_palette.selected = selected_action
            .and_then(|action| {
                self.command_palette
                    .results
                    .iter()
                    .position(|item| item.action == action)
            })
            .or_else(|| {
                let project_action = project_fallback?;
                let current = self.selected_session().map(|session| session.project_id)?;
                self.command_palette
                    .results
                    .iter()
                    .position(|item| item.action == project_action(current))
            })
            .unwrap_or(0);
        self.command_palette
            .scroll
            .scroll_to_item(self.command_palette_scroll_index(self.command_palette.selected));
    }

    fn refresh_command_palette_run_script_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_run_script_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
            if self.qa_project_picker.is_none()
                && let Some(session) = self.selected_session()
                && let Some(index) = candidates.iter().position(|item| {
                    item.action == PaletteAction::ChooseRunScriptProject(session.project_id)
                })
            {
                candidates[..=index].rotate_right(1);
            }
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(
            selected_action.flatten(),
            Some(if self.qa_project_picker.is_some() {
                PaletteAction::ChooseQaProject
            } else {
                PaletteAction::ChooseRunScriptProject
            }),
        );
    }

    fn refresh_command_palette_remove_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_remove_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(
            selected_action.flatten(),
            Some(PaletteAction::RemoveProject),
        );
    }

    fn refresh_command_palette_unarchive_results(&mut self, query: &str, preserve_selection: bool) {
        let selected = preserve_selection
            .then(|| {
                self.command_palette
                    .results
                    .get(self.command_palette.selected)
            })
            .flatten()
            .map(|item| item.action.clone());
        let search = crate::persistence::parse_session_message_search("archived:true");
        let mut candidates = self.command_palette_task_candidates(&search);
        let archived_at = self
            .state
            .sessions
            .iter()
            .filter_map(|session| session.archived_at.map(|at| (session.id, at)))
            .collect::<HashMap<_, _>>();
        for item in &mut candidates {
            if let PaletteAction::SelectTask(id) = item.action {
                item.action = PaletteAction::UnarchiveTask(id);
                item.recency = archived_at.get(&id).copied().unwrap_or_default();
            }
            item.content_match = None;
        }
        candidates.sort_by_key(|item| std::cmp::Reverse(item.recency));
        for (order, item) in candidates.iter_mut().enumerate() {
            item.order = order;
        }
        let query = query.trim();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        candidates.truncate(MAX_UNARCHIVE_RESULTS);
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected, None);
    }

    fn refresh_command_palette_focus_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_focus_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        // On the untouched picker the focused project preselects; once a
        // query is typed the fuzzy order leads instead.
        self.finish_drill_in_refresh(
            selected_action.flatten().or_else(|| {
                (query.is_empty())
                    .then(|| {
                        self.focused_project_id()
                            .map(PaletteAction::ChooseFocusProject)
                    })
                    .flatten()
            }),
            None,
        );
    }

    fn refresh_command_palette_run_script_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_run_script_candidates();
        candidates.insert(
            0,
            CommandPaletteItem::command(
                PaletteSection::Scripts,
                tr!("command_palette.custom_script"),
                "icons/terminal.svg",
                None,
                PaletteAction::OpenCustomScript,
                "custom shell command",
                0,
            ),
        );
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    fn refresh_command_palette_run_script_worktree_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_run_script_worktree_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        // The first row is the task's own workspace — or the checkout when
        // there is none — so a bare Enter takes the default.
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// The change-base picker's rows: the recorded base leads, marked as
    /// current — picking it again is a no-op the executor turns into a
    /// notice — then every other local branch in the composer's recency
    /// order. The worktree's own checked-out branch can never be a base.
    fn command_palette_rebase_base_candidates(&self) -> Vec<CommandPaletteItem> {
        let Some(picker) = self.command_palette.rebase_base.as_ref() else {
            return Vec::new();
        };
        let selected = picker.current_base.clone().unwrap_or_default();
        let branches =
            composer::visible_branch_entries(&picker.branches, &selected, "", unix_time());
        let mut order = 0usize;
        let mut items = Vec::new();
        if let Some(base) = &picker.current_base {
            items.push(CommandPaletteItem {
                section: PaletteSection::Branches,
                label: base.clone(),
                detail: Some(tr!("command_palette.current_base")),
                icon: PaletteIcon::Asset("icons/git-branch.svg"),
                shortcut: None,
                action: PaletteAction::RebaseOntoBranch {
                    workspace: picker.workspace.clone(),
                    branch: base.clone(),
                    onto: picker.current_base.clone(),
                },
                content_match: None,
                search_text: format!("{base} base branch rebase onto"),
                order,
                recency: 0,
            });
            order += 1;
        }
        items.extend(
            branches
                .into_iter()
                .filter(|branch| {
                    Some(&branch.name) != picker.current_base.as_ref()
                        && Some(&branch.name) != picker.current_branch.as_ref()
                })
                .map(|branch| {
                    let item = CommandPaletteItem {
                        section: PaletteSection::Branches,
                        label: branch.name.clone(),
                        detail: None,
                        icon: PaletteIcon::Asset("icons/git-branch.svg"),
                        shortcut: None,
                        action: PaletteAction::RebaseOntoBranch {
                            workspace: picker.workspace.clone(),
                            branch: branch.name.clone(),
                            onto: picker.current_base.clone(),
                        },
                        content_match: None,
                        search_text: format!("{} base branch rebase onto", branch.name),
                        order,
                        recency: 0,
                    };
                    order += 1;
                    item
                }),
        );
        items
    }

    fn refresh_command_palette_rebase_base_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_rebase_base_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// Same ordering as the run-script step — current, then recent, then
    /// newly added — minus projects that cannot host an issue at all.
    /// A remote project's repo check is its daemon's, not this filesystem's,
    /// so remote rows always make the list and the fetch validates them.
    fn command_palette_issue_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless())
            .filter(|project| {
                self.is_remote_project(project.id)
                    || terminals::nearest_repo_root(&project.path).is_some()
            })
            .collect::<Vec<_>>();
        let current = self
            .selected_session()
            .map(|session| session.project_id)
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        run_script::run_script_project_order(current, &recent, &projects)
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!(
                        "{label} {} project github issue",
                        project.path.to_string_lossy()
                    ),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/folder.svg"),
                    shortcut: None,
                    action: PaletteAction::ChooseIssueProject(project_id),
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    /// The template step's rows: "Blank issue" first when `config.yml`
    /// allows it, then Markdown templates, YAML forms, and contact links
    /// — the last two badged as web handoffs. Pending replies give no
    /// rows at all: the loading state doubles as the repo gate, so a
    /// fast Enter cannot reach the form before `gh` answers.
    fn command_palette_issue_template_candidates(&self) -> Vec<CommandPaletteItem> {
        if self.command_palette.issue_templates_pending {
            return Vec::new();
        }
        let mut items = Vec::new();
        if self.command_palette.issue_blank_enabled {
            items.push(CommandPaletteItem {
                section: PaletteSection::Templates,
                label: tr!("command_palette.blank_issue"),
                detail: None,
                icon: PaletteIcon::Asset("icons/file.svg"),
                shortcut: None,
                action: PaletteAction::NewBlankIssue,
                content_match: None,
                search_text: tr!("command_palette.blank_issue_search"),
                order: 0,
                recency: 0,
            });
        }
        let web_hint = tr!("command_palette.opens_on_web");
        let base = items.len();
        items.extend(self.command_palette.issue_templates.iter().enumerate().map(
            |(index, template)| {
                let web = !matches!(
                    template.kind,
                    waku_protocol::workspace::IssueTemplateKind::Markdown
                );
                let icon = if web {
                    "icons/external-link.svg"
                } else {
                    "icons/file.svg"
                };
                let detail = match (&template.about, web) {
                    (Some(about), true) => Some(format!("{about} · {web_hint}")),
                    (Some(about), false) => Some(about.clone()),
                    (None, true) => Some(web_hint.clone()),
                    (None, false) => None,
                };
                CommandPaletteItem {
                    section: PaletteSection::Templates,
                    label: template.name.clone(),
                    detail,
                    icon: PaletteIcon::Asset(icon),
                    shortcut: None,
                    action: PaletteAction::ChooseIssueTemplate(template.clone()),
                    content_match: None,
                    search_text: format!(
                        "{} {} {} issue template",
                        template.name,
                        template.about.as_deref().unwrap_or(""),
                        template.filename
                    ),
                    order: base + index,
                    recency: 0,
                }
            },
        ));
        items
    }

    fn refresh_command_palette_issue_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_issue_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(
            selected_action.flatten(),
            Some(PaletteAction::ChooseIssueProject),
        );
    }

    /// The "Sync branch…" fallback picker's projects — every real project a
    /// repository could live in. Repo-ness is deliberately not pre-filtered:
    /// the pick re-runs the branch fetch, whose "not a repository" state is
    /// the error a repo-less pick should surface.
    fn command_palette_sync_branch_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless())
            .collect::<Vec<_>>();
        let current = self
            .selected_session()
            .map(|session| session.project_id)
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        let counts = self
            .command_palette
            .sync_branch_divergence
            .iter()
            .filter_map(|(id, snapshot)| {
                snapshot
                    .upstream
                    .as_ref()
                    .map(|upstream| (*id, (upstream.ahead, upstream.behind)))
            })
            .collect::<HashMap<Uuid, (u64, u64)>>();
        let mut ordered = run_script::run_script_project_order(current, &recent, &projects);
        let now = waku_protocol::model::unix_time();
        ordered.sort_by_cached_key(|id| {
            self.state
                .sync_branch_project_uses
                .get(id)
                .map(|usage| usage.rank_key(now))
                .unwrap_or_default()
        });
        sync_branch_project_order(ordered, &counts)
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if let waku_client::DaemonKey::Remote(host) = self.project_host(project_id)
                    && let Some(host) = self.remote_host_name(host)
                {
                    detail = format!("{detail} · {host}");
                }
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!(
                        "{label} {} project sync branch",
                        project.path.to_string_lossy()
                    ),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/git-branch.svg"),
                    shortcut: None,
                    action: PaletteAction::ChooseSyncBranchProject(project_id),
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    fn refresh_command_palette_sync_branch_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_sync_branch_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(
            selected_action.flatten(),
            Some(PaletteAction::ChooseSyncBranchProject),
        );
    }

    /// Shift+Enter on the "Sync branch…" project step: sync the highlighted
    /// project's checkout right there — pull, then the chained push — while
    /// the menu stays open so several projects can sync in a row. Enter
    /// still swaps to the branch picker for the picked project. The op's
    /// completion re-probes, so the rows' counts and bands reflect the
    /// post-sync state once it lands.
    fn confirm_sync_branch_project(&mut self, cx: &mut Context<Self>) {
        if self.command_palette.view != CommandPaletteView::SyncBranchProjects {
            return;
        }
        let index = self
            .command_palette
            .selected
            .min(self.command_palette.results.len().saturating_sub(1));
        let Some(item) = self.command_palette.results.get(index) else {
            return;
        };
        let PaletteAction::ChooseSyncBranchProject(project_id) = item.action else {
            return;
        };
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            return;
        };
        let workspace = project.path.clone();
        // The toast names the synced branch — the probe's answer when it
        // has landed, the project name while it is still out.
        let branch = self
            .command_palette
            .sync_branch_divergence
            .get(&project_id)
            .and_then(|snapshot| snapshot.display_branch().map(str::to_owned))
            .unwrap_or_else(|| project.display_name());
        self.record_sync_branch_project_pick(project_id);
        self.start_sync_branch_pull(workspace, branch, cx);
    }

    fn record_sync_branch_project_pick(&mut self, project_id: Uuid) {
        self.state
            .sync_branch_project_uses
            .entry(project_id)
            .or_default()
            .record(waku_protocol::model::unix_time());
        self.save();
    }

    /// The code-block picker's projects — every local-daemon project a
    /// desktop terminal could root at, the block's inferred candidates
    /// first, then the usual recency order.
    fn command_palette_code_block_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless() && !self.is_remote_project(project.id))
            .collect::<Vec<_>>();
        let current = self
            .selected_session()
            .map(|session| session.project_id)
            .filter(|id| projects.iter().any(|project| project.id == *id));
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        let mut order = self.command_palette.code_block_candidates.clone();
        for id in run_script::run_script_project_order(current, &recent, &projects) {
            if !order.contains(&id) {
                order.push(id);
            }
        }
        order
            .into_iter()
            .enumerate()
            .filter_map(|(order, project_id)| {
                let project = projects.iter().find(|project| project.id == project_id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if current == Some(project_id) {
                    detail = format!("{detail} · {}", tr!("command_palette.current"));
                }
                let label = project.display_name();
                Some(CommandPaletteItem {
                    section: PaletteSection::Projects,
                    search_text: format!(
                        "{label} {} project run code block",
                        project.path.to_string_lossy()
                    ),
                    label,
                    detail: Some(detail),
                    icon: PaletteIcon::Asset("icons/folder.svg"),
                    shortcut: None,
                    action: PaletteAction::ChooseCodeBlockProject(project_id),
                    content_match: None,
                    order,
                    recency: 0,
                })
            })
            .collect()
    }

    fn refresh_command_palette_code_block_project_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_code_block_project_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        // The inferred candidate row leads the list, so a bare Enter takes
        // the likeliest project rather than the chat's own.
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    fn refresh_command_palette_issue_template_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_issue_template_candidates();
        if !query.is_empty() {
            candidates = self.score_run_script_items(candidates, query);
        }
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    /// "New task in…" rows: "No project" first (a pick provisions a
    /// projectless scratch workspace rather than binding the task to a
    /// directory), then every registered project (a pick reuses it rather
    /// than duplicating it), then the daemon's directory scan minus those
    /// same paths. Directories resolve through `NewTaskInDirectory`; the
    /// handler decides whether the directory becomes a temporary project
    /// or joins an existing one.
    fn command_palette_new_task_candidates(&self) -> Vec<CommandPaletteItem> {
        let mut order = 0usize;
        let home = self.home_directory.as_deref();
        let directory_item = |order: &mut usize, path: PathBuf, project: Option<&Project>| {
            let current = *order;
            *order += 1;
            let name = project
                .map(|project| project.display_name())
                .unwrap_or_else(|| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned())
                });
            let path_label = settings::abbreviate_home_path(&path, home);
            let detail = match project {
                Some(_) => format!("{} · {}", path_label, tr!("command_palette.project")),
                None => path_label.clone(),
            };
            let icon = match project {
                Some(project) if project.temporary => "icons/folder-clock.svg",
                _ => "icons/folder.svg",
            };
            CommandPaletteItem {
                section: PaletteSection::Directories,
                label: name.clone(),
                detail: Some(detail),
                icon: PaletteIcon::Asset(icon),
                shortcut: None,
                action: PaletteAction::NewTaskInDirectory(
                    path.clone(),
                    self.command_palette.new_task_incognito,
                ),
                content_match: None,
                search_text: format!("{name} {path_label}"),
                order: current,
                recency: 0,
            }
        };
        let no_project_label = tr!("project.no_project_name");
        let mut items = vec![CommandPaletteItem {
            section: PaletteSection::Directories,
            detail: Some(tr!("project.no_project")),
            icon: PaletteIcon::Asset("icons/x.svg"),
            shortcut: None,
            action: PaletteAction::NewTaskProjectless(self.command_palette.new_task_incognito),
            content_match: None,
            search_text: format!("{no_project_label} projectless"),
            order,
            label: no_project_label,
            recency: 0,
        }];
        order += 1;
        items.extend(
            self.state
                .projects
                .iter()
                .filter(|project| !project.is_projectless())
                .map(|project| directory_item(&mut order, project.path.clone(), Some(project))),
        );
        let project_paths: HashSet<PathBuf> = self
            .state
            .projects
            .iter()
            .map(|project| project.path.clone())
            .collect();
        items.extend(
            self.command_palette
                .new_task_directories
                .iter()
                .filter(|path| !project_paths.contains(*path))
                .map(|path| directory_item(&mut order, path.clone(), None)),
        );
        items
    }

    fn refresh_command_palette_new_task_results(&mut self, query: &str, preserve_selection: bool) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_new_task_candidates();
        if !query.is_empty() {
            let search = project_switcher::ProjectSearch::new(query);
            let mut utf32 = Vec::new();
            let mut scored = candidates
                .into_iter()
                .filter_map(|item| {
                    search
                        .score(
                            &item.search_text,
                            &mut self.command_palette.matcher,
                            &mut utf32,
                        )
                        .map(|score| ScoredPaletteItem { score, item })
                })
                .collect::<Vec<_>>();
            scored.sort_by(|a, b| b.score.cmp(&a.score).then(a.item.order.cmp(&b.item.order)));
            candidates = scored.into_iter().map(|scored| scored.item).collect();
        }
        // The daemon scan can return thousands of directories; rows are
        // built eagerly, so the list is capped whether or not a query
        // already narrowed it.
        candidates.truncate(MAX_DIRECTORY_RESULTS);
        self.command_palette.results = candidates;
        self.finish_drill_in_refresh(selected_action.flatten(), None);
    }

    fn refresh_command_palette_resume_results(&mut self, query: &str, preserve_selection: bool) {
        let query = query.trim();
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let mut candidates = self.command_palette_resume_candidates();
        if query.is_empty() {
            candidates.sort_by(|a, b| b.recency.cmp(&a.recency).then(a.order.cmp(&b.order)));
            candidates.truncate(MAX_RESUME_RESULTS);
            self.command_palette.results = candidates;
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
            let mut utf32 = Vec::new();
            let mut scored = candidates
                .into_iter()
                .filter_map(|item| {
                    pattern
                        .score(
                            Utf32Str::new(&item.search_text, &mut utf32),
                            &mut self.command_palette.matcher,
                        )
                        .map(|score| ScoredPaletteItem { score, item })
                })
                .collect::<Vec<_>>();
            scored.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then(b.item.recency.cmp(&a.item.recency))
                    .then(a.item.order.cmp(&b.item.order))
            });
            scored.truncate(MAX_RESUME_RESULTS);
            self.command_palette.results = scored.into_iter().map(|scored| scored.item).collect();
        }
        let provider_selector = self.command_palette_resume_provider_selector();
        self.command_palette.results.insert(0, provider_selector);
        self.command_palette.selected = selected_action
            .flatten()
            .and_then(|action| {
                self.command_palette
                    .results
                    .iter()
                    .position(|item| item.action == action)
            })
            .unwrap_or_else(|| usize::from(self.command_palette.results.len() > 1));
        let scroll_index = self.command_palette_scroll_index(self.command_palette.selected);
        self.command_palette.scroll.scroll_to_item(scroll_index);
    }

    fn refresh_command_palette_resume_provider_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
    ) {
        let selected_action = preserve_selection.then(|| {
            self.command_palette
                .results
                .get(self.command_palette.selected)
                .map(|item| item.action.clone())
        });
        let query = query.trim();
        let mut candidates = self.command_palette_resume_provider_candidates();
        if !query.is_empty() {
            let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
            let mut utf32 = Vec::new();
            let mut scored = candidates
                .into_iter()
                .filter_map(|item| {
                    pattern
                        .score(
                            Utf32Str::new(&item.search_text, &mut utf32),
                            &mut self.command_palette.matcher,
                        )
                        .map(|score| ScoredPaletteItem { score, item })
                })
                .collect::<Vec<_>>();
            scored.sort_by(|left, right| {
                right
                    .score
                    .cmp(&left.score)
                    .then(left.item.order.cmp(&right.item.order))
            });
            candidates = scored.into_iter().map(|scored| scored.item).collect();
        }
        self.command_palette.results = candidates;
        self.command_palette.selected = selected_action
            .flatten()
            .and_then(|action| {
                self.command_palette
                    .results
                    .iter()
                    .position(|item| item.action == action)
            })
            .or_else(|| {
                self.command_palette.results.iter().position(|item| {
                    item.action
                        == PaletteAction::SelectResumeProvider(self.command_palette.resume_provider)
                })
            })
            .unwrap_or(0);
        self.command_palette
            .scroll
            .scroll_to_item(self.command_palette_scroll_index(self.command_palette.selected));
    }

    /// Re-run the open palette's current query. The Prompts section reads
    /// the composer's command index, so a late-arriving discovery refresh
    /// calls this to keep the drawn rows honest. A no-op while closed.
    pub(super) fn refresh_open_command_palette(&mut self, cx: &mut Context<Self>) {
        if !self.command_palette.open {
            return;
        }
        let query = self.command_palette.search.read(cx).content().to_owned();
        self.refresh_command_palette_results(&query, true, cx);
    }

    fn refresh_command_palette_results(
        &mut self,
        query: &str,
        preserve_selection: bool,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette.view != CommandPaletteView::Commands {
            self.update_command_palette_message_search(None, &[], &HashSet::new(), cx);
        }
        match self.command_palette.view {
            CommandPaletteView::WorktreeProjects
            | CommandPaletteView::WorktreeSearch
            | CommandPaletteView::WorktreeTasks => {
                self.refresh_worktree_search(query, preserve_selection);
                return;
            }

            CommandPaletteView::Resume => {
                self.refresh_command_palette_resume_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::ResumeProviders => {
                self.refresh_command_palette_resume_provider_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::RunScriptProjects => {
                self.refresh_command_palette_run_script_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::CustomScript => {
                self.command_palette.results = if let Some(project_id) = self
                    .command_palette
                    .run_script_project
                    .filter(|_| !query.trim().is_empty())
                {
                    vec![CommandPaletteItem::command(
                        PaletteSection::Scripts,
                        tr!("command_palette.run_custom_script"),
                        "icons/terminal.svg",
                        None,
                        PaletteAction::RunCustomScript(project_id, query.to_owned()),
                        "",
                        0,
                    )]
                } else {
                    Vec::new()
                };
                self.finish_drill_in_refresh(None, None);
                return;
            }
            CommandPaletteView::RunScripts => {
                self.refresh_command_palette_run_script_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::RunScriptWorktrees => {
                self.refresh_command_palette_run_script_worktree_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::RemoveProject => {
                self.refresh_command_palette_remove_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::Unarchive => {
                self.refresh_command_palette_unarchive_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::FocusProject => {
                self.refresh_command_palette_focus_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::ShareFileFriends
            | CommandPaletteView::SyncProjects(_)
            | CommandPaletteView::SyncTargets(_, _)
            | CommandPaletteView::ShareProjects
            | CommandPaletteView::ShareProjectFriends(_) => {
                self.refresh_command_palette_share_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::NewTaskIn => {
                self.refresh_command_palette_new_task_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::IssueProjects => {
                self.refresh_command_palette_issue_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::BackupProjects
            | CommandPaletteView::BackupRemotes
            | CommandPaletteView::BackupBranch => {
                self.refresh_backup_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::SyncBranchProjects => {
                self.refresh_command_palette_sync_branch_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::CodeBlockProjects => {
                self.refresh_command_palette_code_block_project_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::IssueTemplates => {
                self.refresh_command_palette_issue_template_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::RebaseBase => {
                self.refresh_command_palette_rebase_base_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::SavePrompt => {
                self.refresh_command_palette_save_prompt_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::RecentPrompts => {
                self.refresh_command_palette_recent_prompts_results(query, preserve_selection);
                return;
            }
            CommandPaletteView::EmployeeChats => {
                self.refresh_command_palette_employee_results(preserve_selection);
                return;
            }
            CommandPaletteView::Commands => {}
        }
        let updater_available = cx
            .try_global::<crate::updater::UpdaterState>()
            .is_some_and(|state| state.0.is_some());
        let selected_action = preserve_selection
            .then(|| {
                self.command_palette
                    .results
                    .get(self.command_palette.selected)
                    .map(|item| item.action.clone())
            })
            .flatten();
        let query = query.trim();
        if query.is_empty() {
            self.command_palette.explicit_history = false;
            self.update_command_palette_message_search(None, &[], &HashSet::new(), cx);
            self.command_palette.results =
                self.command_palette_commands(false, updater_available, cx);
            self.command_palette.selected = palette_selection_index(
                &self.command_palette.results,
                selected_action.as_ref(),
                None,
            );
            let scroll_index = self.command_palette_scroll_index(self.command_palette.selected);
            self.command_palette.scroll.scroll_to_item(scroll_index);
            return;
        }

        let search = crate::persistence::parse_session_message_search(query);
        let needle = search.text.trim();
        if needle.is_empty() {
            self.command_palette.explicit_history = false;
        }
        let normalized_needle = needle.to_lowercase();
        let pattern = Pattern::parse(needle, CaseMatching::Ignore, Normalization::Smart);
        let sidebar_sessions = self
            .sidebar_rows_cached()
            .iter()
            .filter_map(super::sidebar::sidebar_row_session_id)
            .collect::<HashSet<_>>();
        let candidates = self.command_palette_task_candidates(&search);
        let mut utf32 = Vec::new();
        let pins = self
            .state
            .sessions
            .iter()
            .filter(|s| s.pinned_at.is_some())
            .map(|s| (s.id, super::sidebar::sidebar_session_timestamp(s)))
            .collect();
        let mut tasks = if self.command_palette.explicit_history {
            Vec::new()
        } else {
            filter_palette_tasks(&candidates, &search, &pins)
        };
        let history = !needle.is_empty() && tasks.is_empty();
        self.update_command_palette_message_search(
            (history && !candidates.is_empty()).then_some(query),
            &candidates,
            &sidebar_sessions,
            cx,
        );
        if history && self.command_palette.message_matches_query.as_deref() == Some(query) {
            tasks = candidates
                .into_iter()
                .filter_map(|mut item| {
                    let PaletteAction::SelectTask(id) = item.action else {
                        return None;
                    };
                    let hit = self.command_palette.message_matches.get(&id)?;
                    item.content_match = Some(hit.clone());
                    Some(ScoredPaletteItem {
                        score: pattern
                            .score(
                                Utf32Str::new(&hit.snippet, &mut utf32),
                                &mut self.command_palette.matcher,
                            )
                            .unwrap_or_default(),
                        item,
                    })
                })
                .collect();
            tasks.sort_by_key(|row| {
                (
                    Reverse(
                        row.item
                            .content_match
                            .as_ref()
                            .and_then(|hit| hit.relevance)
                            .unwrap_or_default(),
                    ),
                    Reverse(row.score),
                    Reverse(row.item.recency),
                )
            });
        }
        if tasks
            .first()
            .is_some_and(|task| task.item.content_match.is_some())
            && let Some(selected) = selected_action.as_ref()
            && let Some(index) = tasks.iter().position(|task| &task.item.action == selected)
            && index >= MAX_TASK_RESULTS
        {
            tasks.swap(MAX_TASK_RESULTS - 1, index);
        }
        tasks.truncate(MAX_TASK_RESULTS);
        if !history && !needle.is_empty() {
            tasks.push(ScoredPaletteItem {
                score: 0,
                item: CommandPaletteItem::command(
                    PaletteSection::Tasks,
                    tr!("command_palette.search_history"),
                    "icons/search.svg",
                    Some(ShortcutHint::action(&SearchHistory)),
                    PaletteAction::SearchHistory,
                    "",
                    usize::MAX,
                ),
            });
        }

        // A filters-only query is a task search — matching every command
        // against an empty needle would bury it.
        let mut commands = if needle.is_empty() || self.command_palette.explicit_history {
            Vec::new()
        } else {
            self.command_palette_commands(true, updater_available, cx)
                .into_iter()
                .filter_map(|item| {
                    pattern
                        .score(
                            Utf32Str::new(&item.search_text, &mut utf32),
                            &mut self.command_palette.matcher,
                        )
                        .map(|score| ScoredPaletteItem { score, item })
                })
                .collect::<Vec<_>>()
        };
        commands.sort_by(|a, b| b.score.cmp(&a.score).then(a.item.order.cmp(&b.item.order)));

        // A custom command's full name or sufficiently long literal substring
        // is a stronger signal than a built-in action's fuzzy keyword match.
        // Lift literal label matches into their own section so only those rows
        // move ahead of the normal section-ranked results.
        let has_literal_custom_command_match = commands.iter().any(|scored| {
            matches!(&scored.item.action, PaletteAction::RunCustomCommand(_))
                && palette_label_contains_literal_query(&normalized_needle, &scored.item.label)
        });
        let mut best_matches = Vec::new();
        if has_literal_custom_command_match {
            let mut remaining = Vec::with_capacity(commands.len());
            for mut scored in commands.drain(..) {
                if palette_label_contains_literal_query(&normalized_needle, &scored.item.label) {
                    scored.item.section = PaletteSection::BestMatch;
                    best_matches.push(scored);
                } else {
                    remaining.push(scored);
                }
            }
            commands = remaining;
            best_matches.sort_by(|a, b| {
                palette_labels_match_exactly(&normalized_needle, &b.item.label)
                    .cmp(&palette_labels_match_exactly(
                        &normalized_needle,
                        &a.item.label,
                    ))
                    .then(b.score.cmp(&a.score))
                    .then(a.item.order.cmp(&b.item.order))
            });
        }

        let mut scored_results = tasks;
        scored_results.extend(commands);
        order_sections_by_best_score(&mut scored_results);
        let preferred_action = best_matches
            .first()
            .map(|scored| scored.item.action.clone());
        let mut next_results = best_matches
            .into_iter()
            .map(|scored| scored.item)
            .collect::<Vec<_>>();
        next_results.extend(scored_results.into_iter().map(|scored| scored.item));
        if !self.command_palette.explicit_history
            && let Some(selected) = selected_action.as_ref()
        {
            insert_transcript_matches_after_selection(&mut next_results, selected);
        }
        self.command_palette.selected = palette_selection_index(
            &next_results,
            selected_action.as_ref(),
            preferred_action.as_ref(),
        );
        self.command_palette.results = next_results;
        let scroll_index = self.command_palette_scroll_index(self.command_palette.selected);
        self.command_palette.scroll.scroll_to_item(scroll_index);
    }

    fn command_palette_scroll_index(&self, selected: usize) -> usize {
        let mut headers = 0;
        let mut previous = None;
        for item in self.command_palette.results.iter().take(selected + 1) {
            if previous != Some(item.section) {
                if item.section != PaletteSection::Providers {
                    headers += 1;
                }
                previous = Some(item.section);
            }
        }
        selected + headers
    }

    fn move_command_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.command_palette.results.len();
        let Some(next) = next_selection_index(self.command_palette.selected, len, delta) else {
            return;
        };
        self.command_palette.selected = next;
        self.command_palette
            .scroll
            .scroll_to_item(self.command_palette_scroll_index(next));
        cx.notify();
    }

    fn set_command_palette_selection(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.command_palette.results.len() && self.command_palette.selected != index {
            self.command_palette.selected = index;
            cx.notify();
        }
    }

    fn default_resume_provider(&self) -> ProviderKind {
        self.selected_session()
            .map(|session| session.provider)
            .filter(|provider| {
                provider.supports_session_catalog()
                    && !self.state.disabled_providers.contains(provider)
            })
            .or_else(|| {
                ProviderKind::ALL.into_iter().find(|provider| {
                    provider.supports_session_catalog()
                        && !self.state.disabled_providers.contains(provider)
                })
            })
            .unwrap_or_default()
    }

    fn open_command_palette_resume_provider_view(&mut self, cx: &mut Context<Self>) {
        self.command_palette.view = CommandPaletteView::ResumeProviders;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.resume_provider_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    fn open_command_palette_resume_view(
        &mut self,
        provider: Option<ProviderKind>,
        cx: &mut Context<Self>,
    ) {
        let provider = provider.unwrap_or_else(|| self.default_resume_provider());
        self.command_palette.view = CommandPaletteView::Resume;
        self.command_palette.resume_provider = provider;
        self.command_palette.provider_sessions.clear();
        self.command_palette.provider_sessions_pending = true;
        self.command_palette.provider_session_import = None;
        self.command_palette.provider_session_error = None;
        self.command_palette.provider_session_status = ProviderSessionCatalogStatus::Ready;
        self.command_palette.provider_session_generation = self
            .command_palette
            .provider_session_generation
            .wrapping_add(1);
        let generation = self.command_palette.provider_session_generation;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(tr!("command_palette.resume_placeholder"), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();

        let fetch = self
            .store
            .provider_sessions(provider, PROVIDER_SESSION_CATALOG_LIMIT);
        cx.spawn(async move |waku, cx| {
            let result = cx.background_executor().spawn(async move { fetch() }).await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.provider_session_generation != generation
                    || waku.command_palette.resume_provider != provider
                {
                    return;
                }
                waku.command_palette.provider_sessions_pending = false;
                match result {
                    Ok(catalog) => {
                        waku.command_palette.provider_sessions = catalog.sessions;
                        waku.command_palette.provider_session_status = catalog.status;
                        waku.command_palette.provider_session_error = None;
                    }
                    Err(error) => {
                        waku.command_palette.provider_sessions.clear();
                        waku.command_palette.provider_session_error = Some(error.to_string());
                    }
                }
                if waku.command_palette.view == CommandPaletteView::Resume {
                    let query = waku.command_palette.search.read(cx).content().to_owned();
                    waku.refresh_command_palette_results(&query, false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_provider_session(
        &mut self,
        key: waku_client::DaemonKey,
        summary: ProviderSessionSummary,
        history: ProviderSessionHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session_id) = self
            .state
            .sessions
            .iter()
            .find(|session| {
                session
                    .provider_cursor
                    .as_ref()
                    .is_some_and(|cursor| same_provider_session(cursor, &summary.cursor))
            })
            .map(|session| session.id)
        {
            self.close_command_palette(window, cx);
            self.settings_page = None;
            self.select_session(session_id, cx);
            let focus = self.composer_focus(cx);
            window.focus(&focus, cx);
            return;
        }

        // Match on path *and* owner: `/repo` locally and `/repo` on a remote
        // host are different projects.
        let project_id = if let Some(project) = self.state.projects.iter().find(|project| {
            project.path == summary.cwd && self.daemons.project_owner(project.id) == key
        }) {
            project.id
        } else {
            let project = Project::from_path(summary.cwd.clone());
            let project_id = project.id;
            self.daemons.claim_project(project_id, key);
            self.state.projects.push(project);
            Project::resolve_display_names(&mut self.state.projects);
            self.analytics.track(crate::analytics::Event::ProjectAdded);
            project_id
        };
        let provider = summary.provider();
        let runtime_mode = self
            .selected_session()
            .filter(|session| session.project_id == project_id)
            .map(|session| session.runtime_mode)
            .unwrap_or_else(|| self.state.runtime_mode_for_project(project_id));
        let now = unix_time();
        let created_at = if summary.created_at == 0 {
            now
        } else {
            summary.created_at
        };
        let updated_at = summary.updated_at.max(created_at);
        let has_history = !history.messages.is_empty() || !history.turns.is_empty();
        let mut session = AgentSession::new(project_id, provider);
        session.runtime_mode = runtime_mode;
        session.auto_title = Some(summary.title);
        session.provider_cursor = Some(summary.cursor);
        session.created_at = created_at;
        session.updated_at = updated_at;
        session.last_reply_at = has_history.then_some(updated_at);
        session.messages = history.messages;
        session.turns = history.turns;
        let session_id = session.id;
        self.daemons.claim_session(session_id, key);
        self.track_task_created(&session, "imported");
        self.state.push_session(session);

        self.close_command_palette(window, cx);
        self.settings_page = None;
        self.select_session(session_id, cx);
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }

    fn load_command_palette_provider_session(
        &mut self,
        key: waku_client::DaemonKey,
        summary: ProviderSessionSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette.provider_session_import.is_some() {
            return;
        }
        if let Some(session_id) = self
            .state
            .sessions
            .iter()
            .find(|session| {
                session
                    .provider_cursor
                    .as_ref()
                    .is_some_and(|cursor| same_provider_session(cursor, &summary.cursor))
            })
            .map(|session| session.id)
        {
            self.close_command_palette(window, cx);
            self.settings_page = None;
            self.select_session(session_id, cx);
            let focus = self.composer_focus(cx);
            window.focus(&focus, cx);
            return;
        }

        self.command_palette.provider_session_import = Some(summary.cursor.clone());
        self.command_palette.provider_session_error = None;
        self.command_palette.provider_session_generation = self
            .command_palette
            .provider_session_generation
            .wrapping_add(1);
        let generation = self.command_palette.provider_session_generation;
        let cursor = summary.cursor.clone();
        let fetch = self.store.provider_session_history(
            key,
            cursor.clone(),
            summary.cwd.clone(),
            Some(summary.updated_at),
        );
        let window_handle = window.window_handle();
        cx.notify();

        cx.spawn(async move |waku, cx| {
            let result = cx.background_executor().spawn(async move { fetch() }).await;
            let update = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open
                    || waku.command_palette.view != CommandPaletteView::Resume
                    || waku.command_palette.provider_session_generation != generation
                    || waku
                        .command_palette
                        .provider_session_import
                        .as_ref()
                        .is_none_or(|pending| !same_provider_session(pending, &cursor))
                {
                    return None;
                }
                match result {
                    Ok(loaded) => {
                        let mut summary = summary;
                        if let Some(resolved) = loaded.resolved_cwd {
                            summary.cwd = resolved;
                        }
                        Some((summary, loaded.history))
                    }
                    Err(error) => {
                        let error = error.to_string();
                        waku.command_palette.provider_session_import = None;
                        waku.command_palette.provider_session_error = Some(error.clone());
                        waku.show_toast(tr!("command_palette.resume_failed", error = error));
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some((summary, history))) = update else {
                return;
            };
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = waku.update(cx, |waku, cx| {
                    if waku.command_palette.open
                        && waku.command_palette.view == CommandPaletteView::Resume
                        && waku.command_palette.provider_session_generation == generation
                    {
                        waku.import_provider_session(key, summary, history, window, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn execute_command_palette_selection(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = index.unwrap_or(self.command_palette.selected);
        let Some((action, content_match)) = self
            .command_palette
            .results
            .get(index)
            .map(|item| (item.action.clone(), item.content_match.clone()))
        else {
            return;
        };

        if self.command_palette.view == CommandPaletteView::Commands {
            self.command_palette.commands_query =
                self.command_palette.search.read(cx).content().to_owned();
        }

        match action {
            PaletteAction::SearchHistory => {
                self.set_palette_history(true, cx);
                return;
            }
            PaletteAction::SyncTo(friend) => {
                self.command_palette.sync_workspace = None;
                let ambient_path = self.command_palette_git_workspace(cx);
                let ambient = ambient_path
                    .as_ref()
                    .and_then(|path| {
                        match self.main_screen(self.live_deliverable_page().is_some()) {
                            render::MainScreen::Session
                            | render::MainScreen::GitCommitOverview
                            | render::MainScreen::Deliverable
                            | render::MainScreen::VoiceScratchpad => self.workspace_subject().1,
                            render::MainScreen::Projects => self.projects_page,
                            _ => self.focused_project_id(),
                        }
                        .or_else(|| {
                            let mut matches = self
                                .state
                                .projects
                                .iter()
                                .filter(|project| path.starts_with(&project.path));
                            let first = matches.next()?;
                            matches.next().is_none().then_some(first.id)
                        })
                    })
                    .filter(|id| {
                        self.state.projects.iter().any(|project| {
                            project.id == *id && !project.is_projectless() && !project.temporary
                        })
                    });
                let ambient = ambient.filter(|id| !friend || !self.daemons.is_remote_project(*id));
                self.command_palette.sync_workspace = ambient.zip(ambient_path);
                self.open_command_palette_friends_view(
                    match ambient {
                        Some(project) => CommandPaletteView::SyncTargets(project, friend),
                        None => CommandPaletteView::SyncProjects(friend),
                    },
                    cx,
                );
                return;
            }
            PaletteAction::ChooseSyncProject(project, friend) => {
                self.command_palette.sync_workspace = None;
                self.open_command_palette_friends_view(
                    CommandPaletteView::SyncTargets(project, friend),
                    cx,
                );
                return;
            }
            PaletteAction::SearchWorktrees => {
                self.start_worktree_search(cx);
                return;
            }
            PaletteAction::SearchWorktreeProject(project) => {
                self.remember_worktree_search(cx);
                self.load_search_worktrees(project, cx);
                return;
            }
            PaletteAction::SearchWorktree(path) => {
                self.remember_worktree_search(cx);
                self.command_palette.worktree_search.path = Some(path);
                self.set_worktree_search_view(CommandPaletteView::WorktreeTasks, cx);
                return;
            }
            PaletteAction::WorktreeToggleArchived => {
                self.command_palette.worktree_search.archived =
                    !self.command_palette.worktree_search.archived;
                let query = self.command_palette.search.read(cx).content().to_owned();
                self.refresh_worktree_search(&query, true);
                cx.notify();
                return;
            }
            PaletteAction::WorktreeChangeProject => {
                self.back_worktree_search(cx);
                return;
            }
            PaletteAction::WorktreeNewTask => {
                self.create_task_in_search_worktree(window, cx);
                return;
            }
            PaletteAction::StartQa | PaletteAction::EditQaSetup => {
                if !self.state.qa_sessions_enabled {
                    return;
                }
                let edit = action == PaletteAction::EditQaSetup;
                self.open_command_palette_run_script_projects_view(cx);
                self.qa_project_picker = Some(edit);
                self.command_palette.search.update(cx, |input, cx| {
                    input.set_placeholder(tr!("qa.choose_project"), cx)
                });
                self.refresh_command_palette_results("", false, cx);
                return;
            }
            PaletteAction::ChooseQaProject(project_id) => {
                let edit = self.qa_project_picker.take().unwrap_or(false);
                self.close_command_palette(window, cx);
                if edit {
                    self.begin_qa(project_id, true, window, cx);
                } else {
                    self.open_qa_entry(project_id, window, cx);
                }
                return;
            }
            PaletteAction::Resume => {
                self.open_command_palette_resume_view(None, cx);
                return;
            }
            PaletteAction::ChooseResumeProvider => {
                self.open_command_palette_resume_provider_view(cx);
                return;
            }
            PaletteAction::SelectResumeProvider(provider) => {
                self.open_command_palette_resume_view(Some(provider), cx);
                return;
            }
            PaletteAction::ResumeProviderSession(key, summary) => {
                self.load_command_palette_provider_session(key, summary, window, cx);
                return;
            }
            PaletteAction::OpenBackup => {
                self.open_backup_projects(cx);
                return;
            }
            PaletteAction::ChooseBackupProject(project) => {
                self.inspect_backup(project, cx);
                return;
            }
            PaletteAction::ChooseBackupRemote(remote) => {
                if !self.command_palette.backup.pending {
                    self.pick_backup_remote(remote, cx);
                }
                return;
            }
            PaletteAction::ConfirmBackup(target) => {
                if !self.command_palette.backup.pending {
                    self.confirm_backup(target, window, cx);
                }
                return;
            }
            PaletteAction::RetryBackup(project_id) => {
                if !self.command_palette.backup.pending {
                    self.backup_request(
                        project_id,
                        waku_protocol::Command::RetryMergeSubmitBackup { project_id },
                        cx,
                    );
                }
                return;
            }
            PaletteAction::DisableBackup(project_id) => {
                if !self.command_palette.backup.pending {
                    self.backup_request(
                        project_id,
                        waku_protocol::Command::ConfigureMergeSubmitBackup {
                            project_id,
                            target: None,
                        },
                        cx,
                    );
                }
                return;
            }
            PaletteAction::OpenRunScript => {
                self.open_command_palette_run_script_projects_view(cx);
                return;
            }
            PaletteAction::OpenCustomScript => {
                self.command_palette.view = CommandPaletteView::CustomScript;
                self.command_palette.search.update(cx, |input, cx| {
                    input.set_placeholder(tr!("command_palette.custom_script_placeholder"), cx);
                    input.clear(cx);
                });
                self.refresh_command_palette_results("", false, cx);
                cx.notify();
                return;
            }
            PaletteAction::OpenRemoveProject => {
                self.open_command_palette_remove_project_view(cx);
                return;
            }
            PaletteAction::OpenUnarchive => {
                self.open_command_palette_unarchive_view(cx);
                return;
            }
            PaletteAction::OpenFocusProject => {
                self.open_command_palette_focus_project_view(cx);
                return;
            }
            PaletteAction::ShareFileOrFolder => {
                self.open_command_palette_friends_view(CommandPaletteView::ShareFileFriends, cx);
                return;
            }
            PaletteAction::ShareProject => {
                self.open_command_palette_friends_view(CommandPaletteView::ShareProjects, cx);
                return;
            }
            PaletteAction::ChooseShareProject(project) => {
                self.open_command_palette_friends_view(
                    CommandPaletteView::ShareProjectFriends(project),
                    cx,
                );
                return;
            }
            PaletteAction::NewTaskIn => {
                self.open_command_palette_new_task_view(false, cx);
                return;
            }
            PaletteAction::NewIncognitoTaskIn => {
                self.open_command_palette_new_task_view(true, cx);
                return;
            }
            PaletteAction::ChooseRunScriptProject(project_id) => {
                self.open_command_palette_run_scripts_view(project_id, window, cx);
                return;
            }
            PaletteAction::ChooseRunScriptLocation { project, script } => {
                self.open_command_palette_run_script_worktrees_view(project, script, window, cx);
                return;
            }
            PaletteAction::CreateGitHubIssue => {
                self.start_issue_flow(window, cx);
                return;
            }
            PaletteAction::ChooseIssueProject(project_id) => {
                if let Some(project) = self
                    .state
                    .projects
                    .iter()
                    .find(|project| project.id == project_id)
                {
                    let target = issue_dialog::IssueTarget {
                        cwd: project.path.clone(),
                        project: Some(project.id),
                    };
                    self.begin_issue_template_fetch(target, window, cx);
                }
                return;
            }
            PaletteAction::OpenSavePrompt => {
                self.open_command_palette_save_prompt_view(cx);
                return;
            }
            PaletteAction::OpenRecentPrompts => {
                self.open_command_palette_recent_prompts_view(cx);
                return;
            }
            PaletteAction::OpenEmployeeChats => {
                self.open_command_palette_employee_search_view(cx);
                return;
            }
            PaletteAction::ChangeBaseBranch => {
                self.open_command_palette_rebase_base_view(cx);
                return;
            }
            PaletteAction::SavePromptAs(slug) => {
                // The helper decides whether the naming step stays open —
                // a validation failure keeps the typed name editable.
                self.save_prompt_template(&slug, window, cx);
                return;
            }
            _ => {}
        }

        self.close_command_palette(window, cx);
        match action {
            PaletteAction::RestoreRecentPrompt(index) => {
                if let Some(draft) = self.state.recent_prompts.get(index).cloned() {
                    self.restore_recent_prompt(draft, window, cx);
                }
            }
            PaletteAction::NewTask => self.new_session_action(&NewSession, window, cx),
            PaletteAction::NewIncognitoTask => self.new_incognito_session_action(window, cx),
            PaletteAction::NewTerminalIn => {
                // The same project pick ⌘T asks over the boss chat; with
                // no registered projects the chord's own fallback guesses
                // a directory and floats the terminal there.
                if !self.open_terminal_project_switcher(window, cx) {
                    self.new_terminal_action(&NewTerminal, window, cx);
                }
            }
            PaletteAction::CloseIdleTerminals => {
                self.request_close_idle_terminals(window, cx);
            }
            PaletteAction::NavigateTerminal(id, target) => {
                self.navigate_terminal_checkout(id, target, cx);
            }
            PaletteAction::CopyTerminalScrollback(id) => {
                if let Some(terminal) = self.right_panel_terminals.get(&id) {
                    terminal.update(cx, |terminal, cx| terminal.copy_scrollback(cx));
                }
            }
            PaletteAction::SplitTerminalRight => {
                self.split_terminal_action(&SplitTerminal, window, cx)
            }
            PaletteAction::SplitTerminalDown => {
                self.split_terminal_down_action(&SplitTerminalDown, window, cx)
            }
            PaletteAction::NewTaskInDirectory(path, incognito) => {
                self.create_task_in_directory(path, incognito, window, cx)
            }
            PaletteAction::NewTaskProjectless(incognito) => {
                self.create_projectless_task(incognito, window, cx)
            }
            PaletteAction::NewTaskInSameWorktree => self.new_task_in_same_worktree(window, cx),
            PaletteAction::NewIncognitoTaskInSameWorktree => {
                self.new_incognito_task_in_same_worktree(window, cx)
            }
            PaletteAction::OpenProject => self.new_project_action(&NewProject, window, cx),
            PaletteAction::GoToProjects => self.open_projects_page(None, window, cx),
            PaletteAction::GoToInbox => self.open_inbox(window, cx),
            PaletteAction::OpenDuo => self.open_duo_chat(cx),
            PaletteAction::GoToAutomations => self.open_automations_page(window, cx),
            PaletteAction::AddRemoteHost => {
                self.open_settings_action(&OpenSettings, window, cx);
                self.open_settings_page(SettingsPage::Daemon, window, cx);
                self.open_remote_host_editor(None, window, cx);
            }
            PaletteAction::AddFriend => {
                self.open_settings_action(&OpenSettings, window, cx);
                self.open_settings_page(SettingsPage::Friends, window, cx);
                let focus = self.friend_code_input.read(cx).focus();
                window.focus(&focus, cx);
            }
            PaletteAction::CopyFriendCode => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.friends_state.friend_code.clone(),
                ));
                self.show_success_toast(tr!("command_palette.friend_code_copied"));
                cx.notify();
            }
            PaletteAction::ShareFileWithFriend(node_id) => {
                if self
                    .friends_state
                    .friends
                    .iter()
                    .any(|friend| friend.node_id == node_id)
                {
                    self.pick_and_send_file(node_id, cx);
                }
            }
            PaletteAction::SyncToHost(project, host) => {
                self.sync_project_to_host(project, host, cx)
            }
            PaletteAction::SyncToFriend(project, friend) => {
                if let Some(project) = self.state.projects.iter().find(|item| item.id == project) {
                    let project_path = project.path.clone();
                    let client = self.daemon.client();
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                client.request(
                                    Uuid::nil(),
                                    Uuid::nil(),
                                    waku_client::Command::SyncProjectWithFriend {
                                        node_id: friend,
                                        project_path,
                                    },
                                )
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            match result {
                                Ok(_) => this
                                    .show_success_toast(tr!("command_palette.sync_friend_pending")),
                                Err(error) => this.show_toast(tr!(
                                    "friends.command_failed",
                                    error = format!("{error:#}")
                                )),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            PaletteAction::ShareProjectWithFriend { project, friend } => {
                if let Some(project) =
                    self.state.projects.iter().find(|item| {
                        item.id == project && !item.temporary && !item.is_projectless()
                    })
                    && self
                        .friends_state
                        .friends
                        .iter()
                        .any(|item| item.node_id == friend)
                {
                    self.friends_command(
                        waku_client::Command::ShareProjectWithFriend {
                            node_id: friend,
                            project_path: project.path.clone(),
                        },
                        cx,
                    );
                }
            }
            PaletteAction::RemoveProject(project_id) => self.remove_project(project_id, cx),
            PaletteAction::ChooseFocusProject(project_id) => self.focus_project(project_id, cx),
            PaletteAction::UnfocusProject => self.unfocus_project(cx),
            PaletteAction::FocusComposer => self.focus_composer_action(&FocusComposer, window, cx),
            PaletteAction::CreateDraft => self.create_saved_draft(window, cx),
            PaletteAction::DoubleCheck => self.start_double_check(cx),
            PaletteAction::ViewDrafts => self.view_composer_drafts(false, window, cx),
            PaletteAction::HiddenDrafts => self.view_composer_drafts(true, window, cx),
            PaletteAction::CopyIdentifier(identifier) => {
                if let Some(value) = identifier.value(self.selected_session()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                    self.show_success_toast(identifier.copied_message());
                    cx.notify();
                }
            }
            PaletteAction::CollapseSidebarGroups => self.collapse_all_sidebar_groups(cx),
            PaletteAction::GoToNextUnreadCompletion => {
                self.go_to_next_unread_completion_action(&GoToNextUnreadCompletion, window, cx)
            }
            PaletteAction::WeeklyInsights => self.open_weekly(window, cx),
            PaletteAction::MarkAllSessionsRead => self.mark_all_sessions_read(cx),
            PaletteAction::ClearBossTasks => self.clear_boss_tasks(cx),
            PaletteAction::UndoArchive => self.undo_last_archive(cx),
            PaletteAction::UnarchiveTask(id) => self.unarchive_session(id, true, cx),
            PaletteAction::CheckForUpdates => {
                window.dispatch_action(CheckForUpdates.boxed_clone(), cx)
            }
            PaletteAction::ReclaimSpace => self.open_reclaim_dialog(window, cx),
            PaletteAction::ToggleSidebar => self.toggle_sidebar_action(&ToggleSidebar, window, cx),
            PaletteAction::ToggleRightPanel => {
                self.toggle_right_panel_action(&ToggleRightPanel, window, cx)
            }
            PaletteAction::ToggleBigPicture => {
                self.toggle_big_picture_action(&ToggleBigPicture, window, cx)
            }
            PaletteAction::OpenSettings(page) => {
                self.open_settings_action(&OpenSettings, window, cx);
                self.open_settings_page(page, window, cx);
            }
            PaletteAction::FindSetting(page, title) => {
                self.open_settings_action(&OpenSettings, window, cx);
                self.open_settings_page(page, window, cx);
                // Keep the experiments acknowledgement gate intact.
                if !matches!(page, SettingsPage::Experiments | SettingsPage::Boss)
                    || self.state.experiments_warning_acknowledged
                {
                    self.settings_search
                        .update(cx, |input, cx| input.set_content(title, cx));
                } else {
                    self.settings_search.update(cx, |input, cx| input.clear(cx));
                }
            }
            PaletteAction::NewCustomCommand => {
                self.open_settings_action(&OpenSettings, window, cx);
                self.open_settings_page(SettingsPage::Commands, window, cx);
                self.open_custom_command_editor(None, window, cx);
                if let Some(editor) = self.custom_command_editor.as_mut() {
                    editor.exit_settings_on_save = true;
                }
            }
            PaletteAction::OpenEmployeeChat {
                task_id,
                message_id,
            } => {
                // Same landing the Boss History list uses — Inspect keeps
                // archived records archived and lands on the passage.
                self.open_history_hit(task_id, message_id, cx);
            }
            PaletteAction::SelectTask(session_id) => {
                self.settings_page = None;
                // A content match rides the activation: the landing scrolls
                // the transcript to the hit and flashes it.
                if let Some(matched) =
                    content_match.filter(|matched| matched.session_id == session_id)
                {
                    self.pending_transcript_match = Some(PendingTranscriptMatch {
                        session_id,
                        message_id: matched.message_id,
                        query: self
                            .command_palette
                            .message_matches_query
                            .as_deref()
                            .map(str::to_owned)
                            .unwrap_or_default(),
                    });
                }
                self.select_session(session_id, cx);
                let focus = self.composer_focus(cx);
                window.focus(&focus, cx);
            }
            PaletteAction::ToggleWorkspace => {
                // Reachable over Settings; reveal the app so the chip change
                // is visible, then run the same path the keystroke takes.
                self.settings_page = None;
                self.toggle_workspace_action(&ToggleWorkspace, window, cx);
            }
            PaletteAction::OpenOnGitHub => {
                if let Some(url) = self
                    .selected_branch_snapshot()
                    .and_then(|snapshot| branches::github_branch_url(snapshot))
                {
                    cx.open_url(&url);
                }
            }
            PaletteAction::MoveToWorktree => {
                self.settings_page = None;
                if let Some(session_id) = self.state.selected_session {
                    self.move_session_to_worktree(session_id, None, cx);
                }
            }
            PaletteAction::LandChanges => {
                self.land_changes_action(&crate::LandChanges, window, cx);
            }
            PaletteAction::RebaseWorktree { workspace, base } => {
                self.settings_page = None;
                self.start_git_panel_rebase(
                    workspace,
                    base,
                    None,
                    waku_client::git::PullStrategy::Rebase,
                    true,
                    true,
                    cx,
                );
            }
            PaletteAction::RebaseOntoBranch {
                workspace,
                branch,
                onto,
            } => {
                self.settings_page = None;
                // Re-picking the recorded base changes nothing — say so
                // rather than run a rebase that moves nothing.
                if onto.as_deref() == Some(branch.as_str()) {
                    self.show_toast(tr!("command_palette.rebase_base_unchanged", base = branch));
                } else {
                    self.start_git_panel_rebase(
                        workspace,
                        branch,
                        onto,
                        waku_client::git::PullStrategy::Rebase,
                        true,
                        false,
                        cx,
                    );
                }
            }
            PaletteAction::GitHistory(file) => self.show_git_history(file, window, cx),
            PaletteAction::CopyCommitLink(url) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                self.show_toast(tr!("common.copied"));
            }
            PaletteAction::CopyBranchName(workspace) => {
                self.copy_workspace_branch_name(workspace, cx);
            }
            PaletteAction::GitCommit(workspace) => {
                self.open_commit_dialog_in(workspace, window, cx);
            }
            PaletteAction::GitPush(workspace) => self.start_workspace_push(workspace, cx),
            PaletteAction::GitPull(workspace) => self.start_workspace_pull_changes(workspace, cx),
            PaletteAction::GitPullRebase(workspace) => {
                self.start_workspace_sync(workspace, waku_client::git::PullStrategy::Rebase, cx);
            }
            PaletteAction::SyncBranch => {
                self.settings_page = None;
                self.open_sync_branch(window, cx);
            }
            PaletteAction::ChooseSyncBranchProject(project_id) => {
                self.settings_page = None;
                if let Some(path) = self
                    .state
                    .projects
                    .iter()
                    .find(|project| project.id == project_id)
                    .map(|project| project.path.clone())
                {
                    self.record_sync_branch_project_pick(project_id);
                    self.open_sync_branch_in(path, None, window, cx);
                }
            }
            PaletteAction::ChooseCodeBlockProject(project_id) => {
                self.run_code_block_in_project(project_id, window, cx);
            }
            PaletteAction::CompactContext => {
                self.settings_page = None;
                if let Some(session_id) = self.composer_session_id() {
                    self.compact_session(session_id, cx);
                }
            }
            PaletteAction::ToggleRush(session_id) => self.toggle_rush(session_id, cx),
            PaletteAction::ToggleAutomaticVoiceBriefings => {
                self.set_voice_briefing_autoplay(!self.state.voice_briefing_autoplay, cx);
            }
            PaletteAction::GenerateVoiceBriefing => {
                if let Some(session_id) = self.state.selected_session
                    && let Some(message_id) = self.voice_briefing_last_reply(session_id)
                {
                    self.request_voice_briefing(message_id, cx);
                }
            }
            PaletteAction::CancelVoiceBriefing => {
                if let Some(session_id) = self.state.selected_session {
                    for message_id in self.session_briefing_in_flight(session_id) {
                        self.cancel_voice_briefing(message_id, cx);
                    }
                }
            }
            PaletteAction::RunCustomCommand(command_id) => {
                if let Some(command) = self
                    .state
                    .custom_commands
                    .iter()
                    .find(|command| command.id == command_id)
                    .cloned()
                {
                    self.settings_page = None;
                    self.custom_command_editor = None;
                    self.run_custom_command(command, cx);
                }
            }
            PaletteAction::InsertPromptTemplate(command) => {
                self.settings_page = None;
                let text = if command.argument_hint.is_some() {
                    // Keep the `/name ` spelling so the template's argument
                    // flow still applies at submit.
                    format!("/{} ", command.name)
                } else {
                    // Landing the expanded body turns the pick into
                    // "browse → adapt → send" — the prompt text is visible
                    // in the composer instead of expanded invisibly at send.
                    crate::composer_complete::expand_command_template(
                        command.template.as_deref().unwrap_or_default(),
                        "",
                    )
                };
                self.composer
                    .update(cx, |input, cx| input.insert_text(&text, cx));
                let focus = self.composer_focus(cx);
                window.focus(&focus, cx);
            }
            PaletteAction::RevealPromptTemplates => {
                if let Some(home) = self.home_directory.clone() {
                    let dir = prompt_templates_dir(&home);
                    // Reveal needs the folder to exist; creating it beats a
                    // Finder error on a fresh install.
                    match std::fs::create_dir_all(&dir) {
                        Ok(()) => crate::platform::reveal_in_file_manager(&dir, cx),
                        Err(error) => self.show_toast(tr!(
                            "prompt_templates.open_failed",
                            error = error.to_string()
                        )),
                    }
                    cx.notify();
                }
            }
            PaletteAction::ChooseModel | PaletteAction::ToggleUsage => {
                // These popovers are rendered by the composer. If the command
                // came from Settings, reveal one normal app frame first so its
                // persistent menu handle and anchor bounds are current.
                self.settings_page = None;
                let focus = self.composer_focus(cx);
                window.focus(&focus, cx);
                let weak = cx.entity().downgrade();
                let choose_model = matches!(action, PaletteAction::ChooseModel);
                window.on_next_frame(move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if choose_model {
                            this.toggle_model_picker_action(&ToggleModelPicker, window, cx)
                        } else {
                            this.toggle_usage_panel_action(&ToggleUsagePanel, window, cx)
                        }
                    });
                });
            }
            PaletteAction::InspectElements => {
                element_inspector::start(element_inspector::InspectorMode::Elements, window, cx);
            }
            PaletteAction::InspectColors => {
                element_inspector::start(element_inspector::InspectorMode::Colors, window, cx);
            }
            PaletteAction::ToggleAutoRestart => self.toggle_auto_restart(cx),
            PaletteAction::RunCustomScript(project_id, script) => {
                let working_directory = self
                    .state
                    .projects
                    .iter()
                    .find(|project| project.id == project_id && !self.is_remote_project(project_id))
                    .map(|project| project.path.clone());
                if let Some(working_directory) = working_directory
                    && let Some(terminal_id) = self.create_terminal(
                        working_directory,
                        None,
                        Some(CustomCommand::new(script)),
                        cx,
                    )
                {
                    self.settings_page = None;
                    self.select_terminal(terminal_id, window, cx);
                }
            }
            PaletteAction::RunScript {
                project,
                script,
                location,
            } => {
                self.settings_page = None;
                self.run_project_script(project, script, location, window, cx);
            }
            PaletteAction::ChooseIssueTemplate(template) => match template.kind {
                waku_protocol::workspace::IssueTemplateKind::Markdown => {
                    self.open_issue_dialog_from_palette(Some(template), window, cx)
                }
                waku_protocol::workspace::IssueTemplateKind::YamlForm => {
                    if let Some(url) = self.issue_template_web_url(&template) {
                        cx.open_url(&url);
                    }
                }
                waku_protocol::workspace::IssueTemplateKind::ContactLink => {
                    if let Some(url) = &template.url {
                        cx.open_url(url);
                    }
                }
            },
            PaletteAction::NewBlankIssue => {
                self.open_issue_dialog_from_palette(None, window, cx);
            }
            PaletteAction::SearchHistory
            | PaletteAction::Resume
            | PaletteAction::ChooseResumeProvider
            | PaletteAction::SelectResumeProvider(_)
            | PaletteAction::ResumeProviderSession(..)
            | PaletteAction::StartQa
            | PaletteAction::EditQaSetup
            | PaletteAction::ChooseQaProject(_)
            | PaletteAction::SearchWorktrees
            | PaletteAction::SearchWorktreeProject(_)
            | PaletteAction::SearchWorktree(_)
            | PaletteAction::WorktreeToggleArchived
            | PaletteAction::WorktreeChangeProject
            | PaletteAction::WorktreeNewTask
            | PaletteAction::OpenBackup
            | PaletteAction::ChooseBackupProject(_)
            | PaletteAction::ChooseBackupRemote(_)
            | PaletteAction::ConfirmBackup(_)
            | PaletteAction::RetryBackup(_)
            | PaletteAction::DisableBackup(_)
            | PaletteAction::OpenRunScript
            | PaletteAction::OpenCustomScript
            | PaletteAction::ChooseRunScriptProject(_)
            | PaletteAction::ChooseRunScriptLocation { .. }
            | PaletteAction::OpenRemoveProject
            | PaletteAction::OpenFocusProject
            | PaletteAction::OpenUnarchive
            | PaletteAction::ShareFileOrFolder
            | PaletteAction::SyncTo(_)
            | PaletteAction::ChooseSyncProject(_, _)
            | PaletteAction::ShareProject
            | PaletteAction::ChooseShareProject(_)
            | PaletteAction::NewTaskIn
            | PaletteAction::NewIncognitoTaskIn
            | PaletteAction::CreateGitHubIssue
            | PaletteAction::ChooseIssueProject(_)
            | PaletteAction::OpenSavePrompt
            | PaletteAction::OpenRecentPrompts
            | PaletteAction::OpenEmployeeChats
            | PaletteAction::ChangeBaseBranch
            | PaletteAction::SavePromptAs(_) => {
                unreachable!("view-navigation actions are handled before closing the palette")
            }
        }
    }

    /// Flip the dev watcher's auto-restart flag — the file it handed this
    /// app through `GODDARD_DEV_STATE`. Only reachable when the path exists.
    fn toggle_auto_restart(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.dev_state_path.clone() else {
            return;
        };
        let enabled = !self.auto_restart_enabled;
        match write_auto_restart(&path, enabled) {
            Ok(()) => {
                self.auto_restart_enabled = enabled;
                self.show_success_toast(tr!(if enabled {
                    "command_palette.auto_restart_enabled"
                } else {
                    "command_palette.auto_restart_disabled"
                }));
            }
            Err(error) => self.show_toast(tr!(
                "command_palette.auto_restart_failed",
                error = error.to_string()
            )),
        }
        cx.notify();
    }

    pub(super) fn render_command_palette(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.command_palette.open {
            return None;
        }
        let theme = Theme::current(cx);
        let viewport_height = f32::from(window.viewport_size().height);
        let top = (viewport_height * 0.09).clamp(48.0, 72.0);
        let card_max_height = (viewport_height - top - 36.0).max(SEARCH_ROW_HEIGHT).min(
            if self
                .command_palette
                .results
                .iter()
                .any(|item| matches!(item.action, PaletteAction::SelectTask(_)))
            {
                MAX_TASK_CARD_HEIGHT
            } else {
                MAX_CARD_HEIGHT
            },
        );
        let selected = self
            .command_palette
            .selected
            .min(self.command_palette.results.len().saturating_sub(1));
        let search_query = self.command_palette.search.read(cx).content().to_owned();
        let view = self.command_palette.view;
        let resume_view = view == CommandPaletteView::Resume;
        let run_scripts_view = view == CommandPaletteView::RunScripts;
        let issue_templates_view = view == CommandPaletteView::IssueTemplates;
        let resume_session_count = self
            .command_palette
            .results
            .iter()
            .filter(|item| matches!(&item.action, PaletteAction::ResumeProviderSession(..)))
            .count();
        let results_pending = match view {
            CommandPaletteView::WorktreeSearch => self.command_palette.worktree_search.pending,
            CommandPaletteView::WorktreeProjects | CommandPaletteView::WorktreeTasks => false,
            CommandPaletteView::Resume => self.command_palette.provider_sessions_pending,
            CommandPaletteView::Commands => self.command_palette.message_search_pending,
            CommandPaletteView::RunScripts => self.command_palette.run_scripts_pending,
            CommandPaletteView::RunScriptWorktrees => {
                self.command_palette.run_script_worktrees_pending
            }
            CommandPaletteView::NewTaskIn => self.command_palette.new_task_directories_pending,
            CommandPaletteView::IssueTemplates => self.command_palette.issue_templates_pending,
            CommandPaletteView::RebaseBase => self
                .command_palette
                .rebase_base
                .as_ref()
                .is_some_and(|picker| picker.pending),
            CommandPaletteView::BackupRemotes | CommandPaletteView::BackupBranch => {
                self.command_palette.backup.pending
            }
            CommandPaletteView::EmployeeChats => self.command_palette.employee_search_pending,
            CommandPaletteView::ResumeProviders
            | CommandPaletteView::RunScriptProjects
            | CommandPaletteView::CustomScript
            | CommandPaletteView::RemoveProject
            | CommandPaletteView::FocusProject
            | CommandPaletteView::Unarchive
            | CommandPaletteView::ShareFileFriends
            | CommandPaletteView::SyncProjects(_)
            | CommandPaletteView::SyncTargets(_, _)
            | CommandPaletteView::ShareProjects
            | CommandPaletteView::ShareProjectFriends(_)
            | CommandPaletteView::IssueProjects
            | CommandPaletteView::BackupProjects
            | CommandPaletteView::SyncBranchProjects
            | CommandPaletteView::CodeBlockProjects
            | CommandPaletteView::SavePrompt => false,
            CommandPaletteView::RecentPrompts => false,
        };
        let search_error = if view == CommandPaletteView::WorktreeSearch {
            self.command_palette.worktree_search.error.as_ref()
        } else if matches!(
            view,
            CommandPaletteView::BackupRemotes | CommandPaletteView::BackupBranch
        ) {
            self.command_palette.backup.error.as_ref()
        } else {
            (view == CommandPaletteView::Commands)
                .then(|| self.command_palette.message_search_error.as_ref())
                .flatten()
        };
        let search_status_height = if search_error.is_some() { 40.0 } else { 0.0 };
        let show_empty_state = view != CommandPaletteView::CustomScript
            && search_error.is_none()
            && should_show_command_palette_empty_state(
                if resume_view {
                    resume_session_count
                } else {
                    self.command_palette.results.len()
                },
                results_pending,
            );
        let show_loading_state = (view == CommandPaletteView::Commands
            && results_pending
            && self.command_palette.results.is_empty())
            || (view == CommandPaletteView::WorktreeSearch && results_pending)
            || (resume_view
                && resume_session_count == 0
                && self.command_palette.provider_sessions_pending)
            || (run_scripts_view
                && self.command_palette.results.is_empty()
                && self.command_palette.run_scripts_pending)
            || (view == CommandPaletteView::RunScriptWorktrees
                && self.command_palette.results.is_empty()
                && self.command_palette.run_script_worktrees_pending)
            || (view == CommandPaletteView::NewTaskIn
                && self.command_palette.results.is_empty()
                && self.command_palette.new_task_directories_pending)
            || (issue_templates_view
                && self.command_palette.results.is_empty()
                && self.command_palette.issue_templates_pending)
            || (view == CommandPaletteView::RebaseBase
                && self.command_palette.results.is_empty()
                && self
                    .command_palette
                    .rebase_base
                    .as_ref()
                    .is_some_and(|picker| picker.pending))
            || (view == CommandPaletteView::EmployeeChats
                && self.command_palette.results.is_empty()
                && self.command_palette.employee_search_pending);
        let show_placeholder_state = show_empty_state || show_loading_state;
        let results_height = command_palette_results_height(
            &self.command_palette.results,
            show_placeholder_state,
            self.state.ui_font_size,
        )
        .min((card_max_height - SEARCH_ROW_HEIGHT - FOOTER_HEIGHT - search_status_height).max(0.0));
        let card_height = SEARCH_ROW_HEIGHT + results_height + FOOTER_HEIGHT + search_status_height;

        let mut results = div()
            .id("command-palette-results")
            .h(px(results_height))
            .flex_none()
            .overflow_y_scroll()
            .track_scroll(&self.command_palette.scroll)
            .px(px(8.0))
            .pb(px(8.0));

        if show_placeholder_state {
            let error = resume_view
                .then(|| self.command_palette.provider_session_error.clone())
                .flatten();
            let (icon_path, title, hint, spinning) = if show_loading_state {
                (
                    "icons/loader-circle.svg",
                    if view == CommandPaletteView::Commands {
                        tr!("command_palette.searching_history")
                    } else if run_scripts_view {
                        tr!("command_palette.loading_scripts")
                    } else if matches!(
                        view,
                        CommandPaletteView::RunScriptWorktrees | CommandPaletteView::WorktreeSearch
                    ) {
                        tr!("command_palette.loading_worktrees")
                    } else if view == CommandPaletteView::NewTaskIn {
                        tr!("command_palette.loading_directories")
                    } else if issue_templates_view {
                        tr!("command_palette.loading_issue_templates")
                    } else if view == CommandPaletteView::RebaseBase {
                        tr!("command_palette.loading_branches")
                    } else if view == CommandPaletteView::EmployeeChats {
                        tr!("command_palette.searching_employee_chats")
                    } else {
                        tr!("command_palette.loading_sessions")
                    },
                    None,
                    true,
                )
            } else if let Some(error) = error {
                (
                    "icons/alert.svg",
                    tr!("command_palette.could_not_load_sessions"),
                    Some(error),
                    false,
                )
            } else if resume_view
                && self.command_palette.provider_session_status
                    == ProviderSessionCatalogStatus::Unsupported
            {
                (
                    "icons/search.svg",
                    tr!("command_palette.resume_unsupported"),
                    Some(tr!(
                        "command_palette.resume_unsupported_hint",
                        provider = self.command_palette.resume_provider.display_name()
                    )),
                    false,
                )
            } else if resume_view
                && self.command_palette.provider_session_status
                    == ProviderSessionCatalogStatus::BinaryMissing
            {
                (
                    "icons/download.svg",
                    tr!("command_palette.resume_not_installed"),
                    Some(tr!(
                        "command_palette.resume_not_installed_hint",
                        provider = self.command_palette.resume_provider.display_name()
                    )),
                    false,
                )
            } else if resume_view {
                (
                    "icons/search.svg",
                    tr!("command_palette.no_resume_sessions"),
                    Some(tr!("command_palette.no_resume_sessions_hint")),
                    false,
                )
            } else if view == CommandPaletteView::RunScriptProjects {
                (
                    "icons/folder.svg",
                    tr!("command_palette.no_projects"),
                    Some(tr!("command_palette.no_projects_hint")),
                    false,
                )
            } else if view == CommandPaletteView::IssueProjects {
                (
                    "icons/folder.svg",
                    tr!("command_palette.no_projects"),
                    Some(tr!("command_palette.no_issue_projects_hint")),
                    false,
                )
            } else if view == CommandPaletteView::SyncBranchProjects {
                (
                    "icons/folder.svg",
                    tr!("command_palette.no_projects"),
                    Some(tr!("command_palette.no_sync_projects_hint")),
                    false,
                )
            } else if view == CommandPaletteView::BackupRemotes && search_query.is_empty() {
                (
                    "icons/git-branch.svg",
                    tr!("command_palette.backup_no_remotes"),
                    Some(tr!("command_palette.backup_no_remotes_hint")),
                    false,
                )
            } else if view == CommandPaletteView::CodeBlockProjects {
                (
                    "icons/folder.svg",
                    tr!("command_palette.no_projects"),
                    Some(tr!("command_palette.no_code_block_projects_hint")),
                    false,
                )
            } else if issue_templates_view {
                (
                    "icons/github.svg",
                    tr!("command_palette.no_issue_templates"),
                    Some(tr!("command_palette.no_issue_templates_hint")),
                    false,
                )
            } else if run_scripts_view {
                (
                    "icons/terminal.svg",
                    tr!("command_palette.no_scripts"),
                    Some(tr!("command_palette.no_scripts_hint")),
                    false,
                )
            } else if view == CommandPaletteView::NewTaskIn {
                (
                    "icons/folder-search.svg",
                    tr!("command_palette.no_directories"),
                    Some(tr!("command_palette.no_directories_hint")),
                    false,
                )
            } else if view == CommandPaletteView::RebaseBase {
                (
                    "icons/git-branch.svg",
                    tr!("command_palette.no_branches"),
                    Some(tr!("command_palette.no_branches_hint")),
                    false,
                )
            } else if view == CommandPaletteView::EmployeeChats {
                if let Some(error) = self.command_palette.employee_search_error.clone() {
                    (
                        "icons/alert.svg",
                        tr!("command_palette.employee_search_unavailable"),
                        Some(error),
                        false,
                    )
                } else {
                    (
                        "icons/bot.svg",
                        tr!("command_palette.no_employee_chats"),
                        Some(tr!(
                            "command_palette.no_employee_chats_hint",
                            days = self.state.employee_chat_search_days as usize
                        )),
                        false,
                    )
                }
            } else if view == CommandPaletteView::Commands
                && self.command_palette.active_message_query.is_some()
            {
                (
                    "icons/search.svg",
                    tr!("command_palette.no_history"),
                    None,
                    false,
                )
            } else {
                (
                    "icons/search.svg",
                    tr!("command_palette.no_results"),
                    Some(tr!("command_palette.no_results_hint")),
                    false,
                )
            };
            let empty_icon = icon(icon_path, 18.0, theme.text_ghost);
            results = results.child(
                div()
                    .h(px(EMPTY_RESULTS_HEIGHT))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(if spinning {
                        motion::spin(empty_icon)
                    } else {
                        empty_icon.into_any_element()
                    })
                    .child(
                        div()
                            .mt(px(12.0))
                            .ui_text(TextRole::RowTitle)
                            .text_color(theme.text_secondary)
                            .child(title),
                    )
                    .when_some(hint, |empty, hint| {
                        empty.child(
                            div()
                                .max_w(px(540.0))
                                .mt(px(5.0))
                                .ui_text(TextRole::Detail)
                                .text_color(theme.text_tertiary)
                                .child(hint),
                        )
                    })
                    .when(show_loading_state, |empty| {
                        let provider = self.command_palette.resume_provider;
                        empty.child(
                            div()
                                .mt(px(12.0))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(provider_mark(
                                    provider,
                                    13.0,
                                    provider_color(&theme, provider),
                                ))
                                .child(
                                    div()
                                        .ui_text(TextRole::Detail)
                                        .text_color(theme.text_secondary)
                                        .child(provider.display_name().to_owned()),
                                ),
                        )
                    })
                    .when(resume_view && !show_loading_state, |empty| {
                        let provider = self.command_palette.resume_provider;
                        empty.child(
                            div()
                                .id("command-palette-resume-provider")
                                .mt(px(12.0))
                                .h(px(28.0))
                                .px(px(9.0))
                                .rounded(px(10.0))
                                .border(hairline())
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .cursor_default()
                                .hover(|button| button.bg(theme.overlay))
                                .active(|button| button.opacity(0.82))
                                .child(provider_mark(
                                    provider,
                                    13.0,
                                    provider_color(&theme, provider),
                                ))
                                .child(
                                    div()
                                        .text_size(sp(12.5))
                                        .text_color(theme.text_secondary)
                                        .child(provider.display_name().to_owned()),
                                )
                                .child(icon(
                                    "icons/chevron-down.svg",
                                    11.0,
                                    theme.affordance_icon(),
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_command_palette_resume_provider_view(cx);
                                    cx.stop_propagation();
                                })),
                        )
                    }),
            );
        } else {
            let mut previous_section = None;
            for (index, item) in self.command_palette.results.iter().enumerate() {
                let starts_section = previous_section != Some(item.section);
                if starts_section {
                    if item.section != PaletteSection::Providers {
                        results = results.child(
                            div()
                                .h(px(SECTION_HEADER_HEIGHT))
                                .px(px(9.0))
                                .pt(px(10.0))
                                .flex()
                                .items_center()
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_tertiary)
                                .child(
                                    if item.content_match.is_some()
                                        && view == CommandPaletteView::Commands
                                    {
                                        if self.command_palette.explicit_history {
                                            tr!("command_palette.history")
                                        } else {
                                            tr!("command_palette.history_fallback")
                                        }
                                    } else {
                                        item.section.label()
                                    },
                                ),
                        );
                    }
                    previous_section = Some(item.section);
                }

                let highlighted = index == selected;
                let row = div()
                    .id(SharedString::from(format!("command-palette-row-{index}")))
                    .when(
                        starts_section && item.section == PaletteSection::Providers,
                        |row| row.mt(px(PROVIDER_SECTION_TOP_MARGIN)),
                    )
                    .h(px(command_palette_row_height(
                        item,
                        self.state.ui_font_size,
                    )))
                    .px(px(11.0))
                    .rounded(px(11.0))
                    .border(hairline())
                    .border_color(if highlighted {
                        theme.border_strong
                    } else {
                        gpui::transparent_black()
                    })
                    .flex()
                    .items_center()
                    .cursor_default()
                    .when(highlighted, |row| row.bg(theme.overlay_strong))
                    .hover(|row| row.bg(theme.overlay))
                    .active(|row| row.opacity(0.82))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        this.set_command_palette_selection(index, cx);
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_command_palette_selection(Some(index), window, cx);
                        cx.stop_propagation();
                    }));
                let excerpt = item.content_match.as_ref().map(|matched| {
                    div()
                        .min_w_0()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(sp(12.5))
                        .child(palette_content_match_text(
                            matched,
                            &search_query,
                            window,
                            theme,
                        ))
                });
                if let PaletteAction::SelectTask(id) = item.action {
                    results = results.child(
                        row.flex_col()
                            .justify_center()
                            .gap(px(2.0))
                            .child(self.render_session_row_body(
                                id,
                                sidebar::SessionRowSurface::Palette,
                                cx,
                            ))
                            .children(excerpt),
                    );
                    continue;
                }
                let icon_color = match &item.icon {
                    PaletteIcon::Asset(_) => theme.text_secondary,
                    PaletteIcon::Provider(provider) | PaletteIcon::Session { provider, .. } => {
                        provider_color(&theme, *provider)
                    }
                    PaletteIcon::Employee { .. } => theme.text_secondary,
                };
                // A provider row renders through `provider_mark`; an asset row
                // stays a plain tinted icon.
                let row_mark = match &item.icon {
                    PaletteIcon::Asset(path) => icon(path, 16.0, icon_color).into_any_element(),
                    PaletteIcon::Provider(provider) | PaletteIcon::Session { provider, .. } => {
                        provider_mark(*provider, 16.0, icon_color).into_any_element()
                    }
                    PaletteIcon::Employee { session_id, .. } => self
                        .boss_session_identity(*session_id)
                        .map(|identity| self.boss_avatar_animated(&identity, 20.0, cx))
                        .unwrap_or_else(|| {
                            icon("icons/bot.svg", 16.0, icon_color).into_any_element()
                        }),
                };
                let employee_job_title = match &item.icon {
                    PaletteIcon::Employee { job_title, .. } => job_title.clone(),
                    _ => None,
                };
                let session_project = match &item.icon {
                    PaletteIcon::Session { project, .. } => Some(project.clone()),
                    _ => None,
                };
                let importing = match &item.action {
                    PaletteAction::ResumeProviderSession(_, summary) => self
                        .command_palette
                        .provider_session_import
                        .as_ref()
                        .is_some_and(|cursor| same_provider_session(cursor, &summary.cursor)),
                    _ => false,
                };
                let is_script = matches!(item.section, PaletteSection::Scripts);
                let detail = if importing {
                    Some(tr!("command_palette.loading_selected_session"))
                } else {
                    item.detail.clone()
                };
                let shortcut = item
                    .shortcut
                    .as_ref()
                    .and_then(|hint| hint.resolve(window, cx));
                // The "Sync branch…" project step's rows badge the checkout's
                // upstream counts, drawn like the Git panel's branch row.
                let divergence = match &item.action {
                    PaletteAction::ChooseSyncBranchProject(project_id) => self
                        .command_palette
                        .sync_branch_divergence
                        .get(project_id)
                        .and_then(|snapshot| snapshot.upstream.as_ref())
                        .map(|upstream| (upstream.ahead, upstream.behind)),
                    _ => None,
                };
                results = results.child(
                    row.gap(px(10.0))
                        .child(
                            div()
                                .size(px(20.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if importing {
                                    motion::spin(icon("icons/loader-circle.svg", 16.0, icon_color))
                                } else {
                                    row_mark
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_baseline()
                                        // Flex layout does not measure text baselines. Center
                                        // matching text metrics so the folder icon cannot shift
                                        // the project's baseline relative to the other labels.
                                        .when(session_project.is_some(), |row| {
                                            row.items_center().line_height(sp(20.0))
                                        })
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .when(is_script, |label| label.flex_initial())
                                                .when(!is_script, |label| label.flex_1())
                                                .truncate()
                                                .ui_text(TextRole::RowTitle)
                                                .font_weight(if highlighted {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if highlighted {
                                                    theme.text
                                                } else {
                                                    theme.text_secondary
                                                })
                                                .child(item.label.clone()),
                                        )
                                        .when_some(employee_job_title, |row, job_title| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .max_w(px(180.0))
                                                    .child(icon(
                                                        super::boss::job_title_icon(
                                                            job_title.as_ref(),
                                                        ),
                                                        12.0,
                                                        theme.text_tertiary,
                                                    ))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .ui_text(TextRole::Detail)
                                                            .text_color(theme.text_tertiary)
                                                            .child(job_title),
                                                    ),
                                            )
                                        })
                                        .when_some(detail, |row, detail| {
                                            row.child(
                                                div()
                                                    .min_w_0()
                                                    .when(is_script, |detail| {
                                                        detail.flex_1().text_right()
                                                    })
                                                    .truncate()
                                                    .text_size(sp(if session_project.is_some() {
                                                        14.0
                                                    } else {
                                                        12.5
                                                    }))
                                                    .text_color(theme.text_tertiary)
                                                    .child(detail),
                                            )
                                        })
                                        .when_some(session_project, |row, project| {
                                            row.child(
                                                div()
                                                    .max_w(px(180.0))
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(icon(
                                                        "icons/folder.svg",
                                                        12.0,
                                                        theme.text_tertiary,
                                                    ))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .ui_text(TextRole::Detail)
                                                            .text_color(theme.text_tertiary)
                                                            .child(project),
                                                    ),
                                            )
                                        }),
                                )
                                .children(excerpt),
                        )
                        .when_some(divergence, |row, (ahead, behind)| {
                            row.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children(
                                        [
                                            (behind, "icons/arrow-down.svg"),
                                            (ahead, "icons/arrow-up.svg"),
                                        ]
                                        .into_iter()
                                        .filter(|(count, _)| *count > 0)
                                        .map(
                                            |(count, icon_path)| {
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .ui_text(TextRole::Detail)
                                                    .text_color(theme.text_tertiary)
                                                    .child(icon(
                                                        icon_path,
                                                        10.0,
                                                        theme.text_tertiary,
                                                    ))
                                                    .child(count.to_string())
                                                    .into_any_element()
                                            },
                                        ),
                                    ),
                            )
                        })
                        .when_some(shortcut, |row, shortcut| {
                            row.child(
                                div()
                                    .h(px(22.0))
                                    .min_w(px(28.0))
                                    .px(px(7.0))
                                    .rounded(px(9.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme.overlay_strong)
                                    .ui_text(TextRole::Detail)
                                    .text_color(theme.text_tertiary)
                                    .child(shortcut),
                            )
                        }),
                );
            }
        }

        let card =
            div()
                .id("command-palette-card")
                .key_context("CommandPalette")
                .on_action(cx.listener(Self::toggle_command_palette_action))
                .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                    this.move_command_palette_selection(1, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                    this.move_command_palette_selection(-1, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                    this.move_command_palette_selection(isize::MIN, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                    this.move_command_palette_selection(isize::MAX, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectPageDown, _, cx| {
                    this.move_command_palette_selection(PAGE_STEP, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectPageUp, _, cx| {
                    this.move_command_palette_selection(-PAGE_STEP, cx)
                }))
                .on_action(
                    cx.listener(|this, _: &SearchHistory, _, cx| {
                        this.set_palette_history(true, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                    if confirm_within_open_grace(this.command_palette.opened_at, Instant::now()) {
                        return;
                    }
                    this.execute_command_palette_selection(None, window, cx)
                }))
                .on_action(cx.listener(|this, _: &ConfirmKeepOpen, _, cx| {
                    this.confirm_sync_branch_project(cx)
                }))
                .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                    this.dismiss_command_palette(window, cx)
                }))
                .w_full()
                .max_w(px(680.0))
                .h(px(card_height))
                .overflow_hidden()
                .rounded(px(18.0))
                .bg(theme.raised)
                .shadow_xl()
                .relative()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .h(px(SEARCH_ROW_HEIGHT))
                        .px(px(19.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .border_b(hairline())
                        .border_color(theme.separator)
                        .text_size(sp(15.5))
                        .text_color(theme.text)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(self.command_palette.search.clone()),
                        ),
                )
                .child(results)
                .when_some(search_error, |card, error| {
                    card.child(
                        div()
                            .h(px(search_status_height))
                            .flex_none()
                            .px(px(19.0))
                            .flex()
                            .items_center()
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(error.clone()),
                    )
                })
                .child(
                    div()
                        .h(px(FOOTER_HEIGHT))
                        .flex_none()
                        .border_t(hairline())
                        .border_color(theme.separator)
                        .px(px(19.0))
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .children(
                            {
                                let mut hints = vec![
                                    ("↑↓", tr!("command_palette.hint_navigate")),
                                    ("↵", tr!("command_palette.hint_select")),
                                ];
                                if self.command_palette.view
                                    == CommandPaletteView::SyncBranchProjects
                                {
                                    hints.push(("⇧↵", tr!("command_palette.hint_sync")));
                                }
                                if view == CommandPaletteView::Commands
                                    && self.command_palette.explicit_history
                                {
                                    hints.push(("esc", tr!("navigation.back")));
                                } else {
                                    hints.push(("esc", tr!("command_palette.hint_close")));
                                }
                                hints
                            }
                            .into_iter()
                            .map(|(keys, label)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(sp(12.0))
                                    .child(div().text_color(theme.text_tertiary).child(keys))
                                    .child(div().text_color(theme.text_ghost).child(label))
                            }),
                        ),
                );

        let scrim = if theme.is_dark {
            gpui::hsla(0.0, 0.0, 0.0, 0.26)
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.14)
        };
        let layer = div()
            .id("command-palette-layer")
            .absolute()
            .inset_0()
            .occlude()
            .child(motion::scrim_enter("command-palette-layer-enter", scrim))
            .px(px(24.0))
            .pt(px(top))
            .flex()
            .items_start()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_command_palette(window, cx)),
            )
            .child(motion::modal_enter("command-palette-card-enter", card));
        Some(gpui::deferred(layer).with_priority(3).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, candidate: &str) -> Option<u32> {
        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        let mut matcher = crate::composer_complete::matcher();
        let mut buf = Vec::new();
        pattern.score(Utf32Str::new(candidate, &mut buf), &mut matcher)
    }

    #[test]
    fn arriving_transcript_results_preserve_the_selected_task() {
        let selected = PaletteAction::SelectTask(Uuid::new_v4());
        let preferred = PaletteAction::NewTask;
        let item = |action| {
            CommandPaletteItem::command(
                PaletteSection::Tasks,
                "task".into(),
                "icons/search.svg",
                None,
                action,
                "",
                0,
            )
        };
        let reranked = vec![item(preferred.clone()), item(selected.clone())];
        assert_eq!(
            palette_selection_index(&reranked, Some(&selected), Some(&preferred)),
            1
        );
        // A new query still chooses its best match; a removed selection falls back.
        assert_eq!(
            palette_selection_index(&reranked, None, Some(&preferred)),
            0
        );
        assert_eq!(
            palette_selection_index(&reranked[..1], Some(&selected), Some(&preferred)),
            0
        );
    }

    #[test]
    fn transcript_matches_follow_selection_in_rank_order() {
        let task = |is_match| {
            let id = Uuid::new_v4();
            let mut item = CommandPaletteItem::command(
                PaletteSection::Tasks,
                "task".into(),
                "icons/search.svg",
                None,
                PaletteAction::SelectTask(id),
                "",
                0,
            );
            if is_match {
                item.content_match = Some(crate::persistence::SessionMessageMatch {
                    session_id: id,
                    message_id: Uuid::new_v4(),
                    source: MessageRole::Assistant,
                    snippet: "match".into(),
                    relevance: None,
                    session_updated_at: None,
                });
            }
            item
        };
        let best = task(true);
        let next = task(true);
        let before = task(false);
        let selected = task(false);
        let after = task(false);
        let expected = [&before, &selected, &best, &next, &after].map(|item| item.action.clone());
        let selected_action = selected.action.clone();
        let mut results = vec![best, next, before, selected, after];

        insert_transcript_matches_after_selection(&mut results, &selected_action);

        assert_eq!(
            results
                .into_iter()
                .map(|item| item.action)
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn fuzzy_search_matches_command_words_and_initials() {
        assert!(score("open proj", "Open project folder repository").is_some());
        assert!(score("cmptr use", "Computer Use settings accessibility").is_some());
        assert!(score("totally absent", "Open project folder repository").is_none());
    }

    #[test]
    fn task_filter_combines_metadata_and_preserves_pin_and_activity_order() {
        let task = |id, title: &str, recency| {
            let mut item = CommandPaletteItem::command(
                PaletteSection::Tasks,
                title.into(),
                "icons/search.svg",
                None,
                PaletteAction::SelectTask(Uuid::from_u128(id)),
                "",
                id as usize,
            );
            item.recency = recency;
            item
        };
        let candidates = [
            task(1, "Release checklist", 10),
            task(2, " Release Checklist ", 20),
            task(3, "Release checklist", 100),
            task(4, "Release checklist follow-ups", 200),
            task(5, "Release checklist follow-ups", 300),
            task(6, "Release the checklist", 400),
        ];
        let pins = HashMap::from([(Uuid::from_u128(1), 5), (Uuid::from_u128(2), 10)]);
        let mut candidates = candidates;
        candidates[2].search_text.push_str(" Goddard");
        let orders = |query| {
            filter_palette_tasks(
                &candidates,
                &crate::persistence::parse_session_message_search(query),
                &pins,
            )
            .into_iter()
            .map(|row| row.item.order)
            .collect::<Vec<_>>()
        };
        assert_eq!(orders("re check"), [2, 1, 6, 5, 4, 3]);
        assert_eq!(orders("GODD check"), [3]);
        assert_eq!(orders("\"release checklist\""), [2, 1, 5, 4, 3]);
        assert!(orders("godd unrelated").is_empty());
    }

    #[test]
    fn copy_identifier_commands_use_the_selected_tasks_live_ids() {
        let mut session = AgentSession::new(Uuid::nil(), ProviderKind::Codex);
        session.id = Uuid::parse_str("ed28ee51-43cf-4a83-a52f-04c509ca2c09").unwrap();

        assert_eq!(
            PaletteIdentifier::TaskId.value(Some(&session)).as_deref(),
            Some("ed28ee51-43cf-4a83-a52f-04c509ca2c09")
        );
        assert_eq!(
            PaletteIdentifier::AgentCliThreadId.value(Some(&session)),
            None
        );

        session.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "019cfd7a-6942-78b1-9d47-30576c562321".into(),
        });
        assert_eq!(
            PaletteIdentifier::AgentCliThreadId
                .value(Some(&session))
                .as_deref(),
            Some("019cfd7a-6942-78b1-9d47-30576c562321")
        );
    }

    #[test]
    fn provider_session_identity_uses_provider_and_native_id() {
        let listed = ProviderResumeCursor::Claude {
            session_id: "11111111-1111-4111-8111-111111111111".into(),
            resume_at: None,
        };
        let imported = ProviderResumeCursor::Claude {
            session_id: "11111111-1111-4111-8111-111111111111".into(),
            resume_at: Some("native-message".into()),
        };
        let other = ProviderResumeCursor::Codex {
            thread_id: "11111111-1111-4111-8111-111111111111".into(),
        };

        assert!(same_provider_session(&listed, &imported));
        assert!(!same_provider_session(&listed, &other));
    }

    #[test]
    fn scroll_indexes_include_section_headers() {
        let sections = [
            PaletteSection::Tasks,
            PaletteSection::Tasks,
            PaletteSection::Commands,
            PaletteSection::Settings,
        ];
        let scroll_index = |selected: usize| {
            let mut headers = 0;
            let mut previous = None;
            for section in sections.iter().take(selected + 1) {
                if previous != Some(*section) {
                    headers += 1;
                    previous = Some(*section);
                }
            }
            selected + headers
        };
        assert_eq!(scroll_index(0), 1);
        assert_eq!(scroll_index(1), 2);
        assert_eq!(scroll_index(2), 4);
        assert_eq!(scroll_index(3), 6);
    }

    #[test]
    fn arrows_wrap_while_page_and_boundary_keys_clamp() {
        assert_eq!(next_selection_index(0, 5, -1), Some(4));
        assert_eq!(next_selection_index(4, 5, 1), Some(0));
        assert_eq!(next_selection_index(3, 5, PAGE_STEP), Some(4));
        assert_eq!(next_selection_index(1, 5, -PAGE_STEP), Some(0));
        assert_eq!(next_selection_index(2, 5, isize::MIN), Some(0));
        assert_eq!(next_selection_index(2, 5, isize::MAX), Some(4));
        assert_eq!(next_selection_index(0, 0, 1), None);
    }

    #[test]
    fn prompt_names_slugify_to_command_stems() {
        assert_eq!(slugify_prompt_name("Review Diff"), "review-diff");
        assert_eq!(slugify_prompt_name("  tidy  up  "), "tidy-up");
        assert_eq!(slugify_prompt_name("fix: lint!"), "fix-lint");
        assert_eq!(slugify_prompt_name("--leading--"), "leading");
        assert_eq!(slugify_prompt_name("日本語"), "");
        assert_eq!(slugify_prompt_name(""), "");
    }

    #[test]
    fn sections_follow_their_best_score_when_searching() {
        let item = |section: PaletteSection, order: usize| {
            CommandPaletteItem::command(
                section,
                format!("Item {order}"),
                "icons/search.svg",
                None,
                PaletteAction::NewTask,
                "",
                order,
            )
        };
        // Typing "merge": the literal "Merge into dev" custom command must
        // outrank built-in commands that only matched scattered letters in
        // stuffed keywords, despite Commands' better browsing rank.
        let mut scored = vec![
            ScoredPaletteItem {
                score: 10,
                item: item(PaletteSection::Commands, 0),
            },
            ScoredPaletteItem {
                score: 5,
                item: item(PaletteSection::Commands, 1),
            },
            ScoredPaletteItem {
                score: 500,
                item: item(PaletteSection::CustomCommands, 2),
            },
            ScoredPaletteItem {
                score: 40,
                item: item(PaletteSection::Tasks, 3),
            },
            ScoredPaletteItem {
                score: 40,
                item: item(PaletteSection::Settings, 4),
            },
        ];
        order_sections_by_best_score(&mut scored);
        let sections = scored
            .iter()
            .map(|scored| scored.item.section)
            .collect::<Vec<_>>();
        assert_eq!(
            sections,
            [
                PaletteSection::CustomCommands,
                // Equal scores fall back to browsing rank: Tasks before Settings.
                PaletteSection::Tasks,
                PaletteSection::Settings,
                PaletteSection::Commands,
                PaletteSection::Commands,
            ]
        );
    }

    /// The sync picker's bands: checkouts ahead of their upstream lead,
    /// behind follow, the rest last — and each band keeps the MRU order the
    /// sequence came in with rather than re-ranking by count size.
    #[test]
    fn sync_branch_project_order_bands_by_divergence() {
        let id = |n: u128| Uuid::from_u128(n);
        let ordered = vec![id(0), id(1), id(2), id(3), id(4)];
        let counts = HashMap::from([
            (id(1), (0_u64, 2_u64)), // behind only
            (id(3), (5_u64, 1_u64)), // ahead and behind — ahead wins the band
            (id(4), (1_u64, 0_u64)), // ahead only
        ]);
        assert_eq!(
            sync_branch_project_order(ordered, &counts),
            [id(3), id(4), id(1), id(0), id(2)]
        );
    }

    /// Recency ranks inside a band — the MRU sequence's order is preserved,
    /// so a less-recent ahead checkout still trails a more-recent one, and
    /// unprobed or untracked projects keep their MRU slots at the tail.
    #[test]
    fn sync_branch_project_order_keeps_mru_within_bands() {
        let id = |n: u128| Uuid::from_u128(n);
        let ordered = vec![id(0), id(1), id(2), id(3)];
        let counts = HashMap::from([(id(0), (1_u64, 0_u64)), (id(2), (7_u64, 0_u64))]);
        assert_eq!(
            sync_branch_project_order(ordered, &counts),
            [id(0), id(2), id(1), id(3)]
        );
        // A zero-count entry orders like a missing one — synced and
        // never-probed projects share the tail band.
        let counts = HashMap::from([(id(1), (0_u64, 0_u64))]);
        assert_eq!(
            sync_branch_project_order(vec![id(0), id(1), id(2)], &counts),
            [id(0), id(1), id(2)]
        );
    }

    #[test]
    fn no_results_appears_only_after_background_search_settles() {
        assert!(!should_show_command_palette_empty_state(0, true));
        assert!(should_show_command_palette_empty_state(0, false));
        assert!(!should_show_command_palette_empty_state(1, false));
    }

    #[test]
    fn result_height_hugs_rows_and_section_headers() {
        let item = |section, order| {
            CommandPaletteItem::command(
                section,
                format!("Item {order}"),
                "icons/search.svg",
                None,
                if section == PaletteSection::Tasks {
                    PaletteAction::SelectTask(Uuid::new_v4())
                } else {
                    PaletteAction::NewTask
                },
                "",
                order,
            )
        };
        let items = vec![
            item(PaletteSection::Tasks, 0),
            item(PaletteSection::Tasks, 1),
            item(PaletteSection::Commands, 2),
        ];
        assert_eq!(
            command_palette_results_height(&items, false, 14.),
            SECTION_HEADER_HEIGHT * 2.0
                + NavigationRow::STANDARD.height(14.) * 2.
                + RESULT_ROW_HEIGHT
                + RESULTS_BOTTOM_PADDING
        );
        assert_eq!(
            command_palette_results_height(&[], true, 14.),
            EMPTY_RESULTS_HEIGHT + RESULTS_BOTTOM_PADDING
        );
        let providers = vec![
            item(PaletteSection::Providers, 0),
            item(PaletteSection::Providers, 1),
        ];
        assert_eq!(
            command_palette_results_height(&providers, false, 14.),
            PROVIDER_SECTION_TOP_MARGIN + RESULT_ROW_HEIGHT * 2.0 + RESULTS_BOTTOM_PADDING
        );
    }

    #[test]
    fn employee_chat_search_window_bounds_by_days() {
        let now = 30 * 86_400;
        assert_eq!(employee_chat_search_after(now, 3), 27 * 86_400);
        assert_eq!(employee_chat_search_after(now, 30), 0);
        // A huge setting widens to the epoch instead of wrapping the bound.
        assert_eq!(employee_chat_search_after(now, u32::MAX), 0);
        assert_eq!(employee_chat_search_after(100, 3), 0);
    }

    fn employee_hit(task: u8, message: u8) -> waku_protocol::model::AgentHistorySearchHit {
        waku_protocol::model::AgentHistorySearchHit {
            task_id: Uuid::from_u128(task as u128),
            kind: waku_protocol::model::HistorySourceKind::Employee,
            title: format!("employee {task}"),
            project: "project".into(),
            person: Some(format!("employee {task}")),
            job_title: Some("Add a thing".into()),
            employee_expired: Some(false),
            status: waku_protocol::model::SessionStatus::Idle,
            archived: false,
            created_at: 10,
            updated_at: 20,
            message_id: Uuid::from_u128(message as u128),
            role: waku_protocol::model::MessageRole::Assistant,
            recorded_by: None,
            excerpt: "the matched passage".into(),
            excerpt_matched: true,
            excerpt_at: 15,
            matched_terms: vec!["matched".into()],
            title_matched: false,
            matched_messages: 1,
        }
    }

    #[test]
    fn employee_chat_hit_items_land_on_the_matched_message() {
        let hit = employee_hit(7, 9);
        let item = employee_chat_hit_item(&hit, 0);
        assert_eq!(
            item.action,
            PaletteAction::OpenEmployeeChat {
                task_id: Uuid::from_u128(7),
                message_id: Uuid::from_u128(9),
            }
        );
        assert_eq!(item.section, PaletteSection::EmployeeChats);
        assert_eq!(item.label, "employee 7");
        // The person's name repeats the title — the detail drops it and
        // keeps the distinguishing fields.
        assert_eq!(item.detail.as_deref(), Some("project"));
        assert!(matches!(
            &item.icon,
            PaletteIcon::Employee {
                session_id,
                job_title: Some(job_title),
            } if *session_id == Uuid::from_u128(7) && job_title.as_ref() == "Add a thing"
        ));
        assert!(item.search_text.contains("Add a thing"));
        let matched = item.content_match.expect("excerpt rides the row");
        assert_eq!(matched.session_id, Uuid::from_u128(7));
        assert_eq!(matched.message_id, Uuid::from_u128(9));
        assert_eq!(matched.snippet, "the matched passage");

        // Archived and expired records flag themselves in the detail.
        let mut settled = employee_hit(8, 9);
        settled.archived = true;
        settled.employee_expired = Some(true);
        settled.job_title = None;
        let detail = employee_chat_hit_item(&settled, 1)
            .detail
            .expect("settled metadata line");
        assert!(detail.contains("project"));
        assert!(!detail.contains("Add a thing"));

        // An empty excerpt draws a plain row, not a blank passage line.
        let mut bare = employee_hit(9, 9);
        bare.excerpt.clear();
        assert!(employee_chat_hit_item(&bare, 2).content_match.is_none());
    }

    #[test]
    fn confirm_grace_swallows_only_the_scrollback_chord() {
        let opened = Instant::now();
        assert!(confirm_within_open_grace(
            Some(opened),
            opened + Duration::from_millis(50)
        ));
        assert!(!confirm_within_open_grace(
            Some(opened),
            opened + CONFIRM_OPEN_GRACE
        ));
        assert!(!confirm_within_open_grace(
            Some(opened),
            opened + Duration::from_secs(10)
        ));
        assert!(!confirm_within_open_grace(None, opened));
    }
}
