//! The Git tab hosts the working tree and commit history. A selected commit
//! opens its diff in the main area and exposes its file tree in the tab.
//!
//! Git reads and mutations use daemon workspace requests on the background
//! executor; render reads the resulting state.

use std::rc::Rc;

use gpui::{
    ElementId, HighlightStyle, InteractiveText, KeyBinding, PathBuilder, Point, StyledText, Task,
    UnderlineStyle, actions,
};

use waku_client::git::{
    CommitEntry, GitFileChange, GitPanelSnapshot, LandOutcome, LandTarget, PullOutcome,
    PullStrategy, RebaseOutcome, SyncInProgress, UpstreamStatus,
};
use waku_client::workspace::{CommitSearchScope, WorkspaceOperation, WorkspaceResult};

use crate::ui::ActivationExt;
use crate::ui::style::{DesktopStyle, TextRole};

use super::*;

actions!(
    waku_git_panel,
    [
        GitPanelPrimaryAction,
        ConfirmGitPanelModal,
        DismissGitPanelModal,
        FocusCommitSearch,
        ConfirmCommitSearch,
        ClearCommitSearch,
        NextCommitSearchResult,
        PreviousCommitSearchResult
    ]
);

const PANEL_CONTEXT: &str = "GitPanel";
const PANEL_INPUT_CONTEXT: &str = "GitPanel > TextInput";
const COMMIT_SEARCH_CONTEXT: &str = "GitCommitSearch";
const COMMIT_ROW_CONTEXT: &str = "GitCommitRow";
const COMMIT_SEARCH_INPUT_CONTEXT: &str = "GitCommitSearch > TextInput";
const COMMIT_OVERVIEW_CONTEXT: &str = "GitCommitOverview";
const MODAL_CONTEXT: &str = "GitPanelModal";

/// The journal action a finished panel operation was — the same kinds
/// `GitActionFinished` reports, as the journal's closed vocabulary.
fn journal_git_action(pending: &GitPanelPending) -> Option<action_predictions::JournalAction> {
    use action_predictions::JournalAction as J;
    match pending {
        GitPanelPending::Committing => Some(J::GitCommit),
        GitPanelPending::Pushing => Some(J::GitPush),
        GitPanelPending::PushingBase | GitPanelPending::SyncingBase => Some(J::GitSyncBase),
        GitPanelPending::Syncing(_) | GitPanelPending::Pulling => Some(J::GitSync),
        GitPanelPending::Landing => Some(J::GitLand),
        GitPanelPending::Rebasing => Some(J::GitRebase),
        GitPanelPending::AbortingSync | GitPanelPending::Generating { .. } => None,
    }
}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-f", FocusCommitSearch, Some(PANEL_CONTEXT)),
        KeyBinding::new("escape", ClearCommitSearch, Some(COMMIT_SEARCH_CONTEXT)),
        KeyBinding::new("secondary-c", crate::input::Copy, Some(COMMIT_ROW_CONTEXT)),
        KeyBinding::new(
            "enter",
            ConfirmCommitSearch,
            Some(COMMIT_SEARCH_INPUT_CONTEXT),
        ),
        KeyBinding::new(
            "down",
            NextCommitSearchResult,
            Some(COMMIT_SEARCH_INPUT_CONTEXT),
        ),
        KeyBinding::new(
            "up",
            PreviousCommitSearchResult,
            Some(COMMIT_SEARCH_INPUT_CONTEXT),
        ),
        KeyBinding::new(
            "secondary-enter",
            GitPanelPrimaryAction,
            Some(PANEL_INPUT_CONTEXT),
        ),
        KeyBinding::new(
            "secondary-enter",
            GitPanelPrimaryAction,
            Some(PANEL_CONTEXT),
        ),
        // Dismissal works from the modal itself and from anywhere in the
        // panel, so Escape still reaches it while the input holds focus.
        KeyBinding::new("escape", DismissGitPanelModal, Some(PANEL_CONTEXT)),
        KeyBinding::new(
            "escape",
            DismissGitPanelModal,
            Some(COMMIT_OVERVIEW_CONTEXT),
        ),
        KeyBinding::new(
            "up",
            PreviousCommitSearchResult,
            Some(COMMIT_OVERVIEW_CONTEXT),
        ),
        KeyBinding::new(
            "down",
            NextCommitSearchResult,
            Some(COMMIT_OVERVIEW_CONTEXT),
        ),
        KeyBinding::new("escape", DismissGitPanelModal, Some(MODAL_CONTEXT)),
        // Enter on the card runs the modal's primary action; a focused
        // button consumes its own Enter before this sees it.
        KeyBinding::new("enter", ConfirmGitPanelModal, Some(MODAL_CONTEXT)),
    ]);
}

/// `git log` page size for the commits section; more arrive as the list
/// scrolls to its end.
const GIT_PANEL_COMMIT_PAGE: usize = 100;
/// Resolve the open card first, then alternate between the closest rows.
const PREVIEW_OFFSETS: [isize; 5] = [0, -1, 1, -2, 2];
const GIT_PANEL_FILE_ROW_HEIGHT: f32 = 26.0;
const GIT_PANEL_COMMIT_ROW_HEIGHT: f32 = 26.0;
/// How far a file row's diff preview crosses the panel's left edge — the
/// card reads as peeking out from behind it rather than covering the row.
const GIT_PANEL_DIFF_OVERLAP: f32 = 2.0;
const GIT_PANEL_DIFF_WIDTH: f32 = 560.0;
const GIT_PANEL_DIFF_MAX_HEIGHT: f32 = 360.0;
/// The diff card's corner radius — also the body's bottom inset.
/// `overflow_hidden` clips to a rectangle, not the card's corner curve, so a
/// full-bleed row fill painted to the card's bottom edge would overrun the
/// rounded corners; the scroll viewport and its scrollbar stop short of the
/// corner curve instead.
const GIT_PANEL_DIFF_CARD_RADIUS: f32 = 12.0;
const GIT_PANEL_HOVER_OPEN_DELAY: Duration = Duration::from_millis(350);
const GIT_PANEL_HOVER_CLOSE_DELAY: Duration = Duration::from_millis(150);
const GIT_PANEL_MODAL_HEIGHT: f32 = 520.0;

/// What the panel's background task is doing. The action button renders the
/// pending label while one is in flight and refuses to start a second.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GitPanelPending {
    Generating {
        include_unstaged: bool,
    },
    Committing,
    Pushing,
    /// The landed notice's base push — distinct so its failure can open
    /// the push modal rather than the panel's error line.
    PushingBase,
    Syncing(PullStrategy),
    /// The manual suggestion's guarded fast-forward pull.
    Pulling,
    /// The failure modal's "Sync & retry push": a `SyncBase` pull whose
    /// clean outcome re-fires the push it is recovering.
    SyncingBase,
    Landing,
    Rebasing,
    AbortingSync,
}

impl GitPanelPending {
    fn label(&self) -> String {
        match self {
            GitPanelPending::Generating { .. } => tr!("commit.generating_message"),
            GitPanelPending::Committing => tr!("commit.committing"),
            GitPanelPending::Pushing | GitPanelPending::PushingBase => tr!("commit.pushing"),
            GitPanelPending::SyncingBase | GitPanelPending::Syncing(PullStrategy::Rebase) => {
                tr!("git_panel.syncing_rebase")
            }
            GitPanelPending::Syncing(PullStrategy::Merge) => tr!("git_panel.syncing_merge"),
            GitPanelPending::Pulling => tr!("git_panel.pulling"),
            GitPanelPending::Landing => tr!("git_panel.landing"),
            GitPanelPending::Rebasing => tr!("git_panel.rebasing"),
            GitPanelPending::AbortingSync => tr!("git_panel.aborting"),
        }
    }
}

/// Which integration left the checkout conflicted — a pull the panel
/// started, or a land that stopped midway. Both carry the workspace so the
/// modal's actions still work with the panel closed; `/land` can raise the
/// modal from the composer without the panel open at all.
#[derive(Clone, Debug)]
pub(super) enum SyncConflict {
    Pull {
        in_progress: SyncInProgress,
        workspace: PathBuf,
        /// Working-tree paths still carrying conflict markers.
        files: Vec<String>,
        /// The "Sync branch…" modal raised this one — its checkout may not be
        /// the selected task's, so Resolve in chat opens a fresh chat rooted
        /// at `workspace` instead of pasting into the current composer.
        new_chat: bool,
    },
    Land {
        in_progress: SyncInProgress,
        base: String,
        workspace: PathBuf,
        /// Working-tree paths still carrying conflict markers.
        files: Vec<String>,
        /// The originating `/land` receipt: (session, message/operation).
        transcript: Option<(Uuid, Uuid)>,
    },
    /// A "Change base branch" rebase that stopped midway. `base` is the new
    /// base being moved onto — it becomes the session's recorded base only
    /// once the conflict is handed to a chat or retried as a merge, never
    /// on abort.
    Rebase {
        in_progress: SyncInProgress,
        base: String,
        workspace: PathBuf,
        /// Working-tree paths still carrying conflict markers.
        files: Vec<String>,
    },
}

impl SyncConflict {
    fn in_progress(&self) -> SyncInProgress {
        match self {
            SyncConflict::Pull { in_progress, .. }
            | SyncConflict::Land { in_progress, .. }
            | SyncConflict::Rebase { in_progress, .. } => *in_progress,
        }
    }

    fn workspace(&self) -> PathBuf {
        match self {
            SyncConflict::Pull { workspace, .. }
            | SyncConflict::Land { workspace, .. }
            | SyncConflict::Rebase { workspace, .. } => workspace.clone(),
        }
    }

    fn files(&self) -> &[String] {
        match self {
            SyncConflict::Pull { files, .. }
            | SyncConflict::Land { files, .. }
            | SyncConflict::Rebase { files, .. } => files,
        }
    }
}

/// The prompt Resolve in chat hands the composer — and the auto-resolve
/// setting sends outright. Pull conflicts continue with `rebase --continue`
/// or `merge --continue`; a land still owes its base the fast-forward
/// afterward, so its prompts name it.
fn sync_conflict_prompt(conflict: &SyncConflict) -> String {
    match conflict {
        SyncConflict::Pull {
            in_progress: SyncInProgress::Rebase,
            ..
        } => tr!("git_panel.resolve_rebase_prompt"),
        SyncConflict::Pull {
            in_progress: SyncInProgress::Merge,
            ..
        } => tr!("git_panel.resolve_merge_prompt"),
        SyncConflict::Land {
            in_progress: SyncInProgress::Rebase,
            base,
            ..
        } => tr!("git_panel.resolve_land_rebase_prompt", base = base),
        SyncConflict::Land {
            in_progress: SyncInProgress::Merge,
            base,
            ..
        } => tr!("git_panel.resolve_land_merge_prompt", base = base),
        SyncConflict::Rebase {
            in_progress: SyncInProgress::Rebase,
            base,
            ..
        } => tr!("git_panel.resolve_rebase_onto_prompt", base = base),
        SyncConflict::Rebase {
            in_progress: SyncInProgress::Merge,
            base,
            ..
        } => tr!("git_panel.resolve_merge_onto_prompt", base = base),
    }
}

pub(super) struct GitPanelOperation {
    pub id: Uuid,
    pub workspace: PathBuf,
    pub pending: GitPanelPending,
    /// The spinner toast raised on the operation's behalf. `finish_git_panel_op`
    /// settles it to the outcome, or retires it when a modal takes over.
    pub toast_id: Option<u64>,
    /// Composer `/land` updates the message with this operation's ID in place.
    pub transcript_session: Option<Uuid>,
    /// This operation came from the "Sync branch…" command — its pull chains
    /// a push, and pull conflicts resolve in a fresh chat on the checkout.
    pub sync_branch: bool,
    /// The branch picked by that command, when this is its initial pull or
    /// the push a clean one chains. A "Merge instead" retry inherits the
    /// origin marker but not this name.
    pub sync_branch_name: Option<String>,
    /// The base a `PushingBase`/`SyncingBase` op targets — the failure
    /// modal quotes it back when the run ends badly.
    pub base: Option<String>,
    /// The landed task offered Archive while this push was running.
    pub archive_follow_up: Option<push_base::ArchiveFollowUp>,
}

/// Everything the panel needs, created when the panel opens and rebuilt when
/// the selected session moves to a different checkout.
pub(super) struct GitPanelState {
    pub id: Uuid,
    pub workspace: PathBuf,
    /// The session's recorded base branch — forwarded to `InspectGitPanel`
    /// and `Land` so the daemon resolves the same target.
    pub base: Option<String>,
    pub invocation: Option<crate::git_commit::AgentInvocation>,
    pub message: Entity<TextInput>,
    pub history_maximized: bool,
    pub expand_clean: bool,
    pub snapshot: Option<GitPanelSnapshot>,
    pub snapshot_loading: bool,
    /// Load or operation failure, shown under the commit box.
    pub error: Option<String>,
    pub commits: Vec<CommitEntry>,
    commit_previews: HashMap<String, CommitEntry>,
    last_page_scroll: Pixels,
    commit_search: GitCommitSearch,
    pub commits_loading: bool,
    /// Base ref requested for the history list when a task is choosing its
    /// starting branch. `None` asks the daemon to resolve the default base.
    pub commit_base: Option<String>,
    /// New-task drafts list the selected base branch rather than the
    /// currently checked-out branch.
    pub commits_from_base: bool,
    /// Browsing history never changes the draft's starting ref.
    preview_override: Option<String>,
    /// `git log` returned a short page — the history is exhausted.
    pub commits_exhausted: bool,
    /// The collapsed upstream section above the log: commits the tracking
    /// branch has that this checkout lacks. Fetched on first expand and
    /// refetched alongside the log; a single page is plenty for a section
    /// whose whole point is how far the checkout trails.
    pub upstream_expanded: bool,
    pub upstream_commits: Vec<CommitEntry>,
    pub upstream_commits_loading: bool,
    pub changes_scroll: ScrollHandle,
    pub changes_scrollbar: Rc<ScrollbarState>,
    pub commits_scroll: ScrollHandle,
    pub commits_scrollbar: Rc<ScrollbarState>,
    pub action_focus: FocusHandle,
    pub land_focus: FocusHandle,
}

impl GitPanelState {
    fn history_base(&self) -> Option<String> {
        self.preview_override
            .as_ref()
            .or(self.commit_base.as_ref())
            .cloned()
    }
}

struct GitCommitSearch {
    input: Entity<TextInput>,
    query: String,
    all_refs: bool,
    file: Option<String>,
    entries: Vec<CommitEntry>,
    next_offset: Option<usize>,
    selected: usize,
    loading: bool,
    failed: bool,
    generation: u64,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    scrollbar: Rc<ScrollbarState>,
}

impl GitCommitSearch {
    fn new(input: Entity<TextInput>) -> Self {
        Self {
            input,
            query: String::new(),
            all_refs: false,
            file: None,
            entries: Vec::new(),
            next_offset: None,
            selected: 0,
            loading: false,
            failed: false,
            generation: 0,
            task: None,
            scroll: ScrollHandle::new(),
            scrollbar: ScrollbarState::new(),
        }
    }

    fn active(&self) -> bool {
        self.file.is_some() || !self.query.is_empty()
    }
}

/// A file row's hover preview state, tracked per `(path, staged)` pair.
pub(super) enum GitPanelFileDiff {
    Loading,
    Ready { snapshot: Arc<ReviewDiffSnapshot> },
    Failed(SharedString),
}

pub(super) struct GitPanelDiffHover {
    pub path: String,
    pub staged: bool,
    pub row_hovered: bool,
    pub card_hovered: bool,
    pub open: bool,
    pub scroll_handle: ScrollHandle,
    pub scrollbar: Rc<ScrollbarState>,
}

impl GitPanelDiffHover {
    fn targets(&self, path: &str, staged: bool) -> bool {
        self.path == path && self.staged == staged
    }
}

/// History rows have the message immediately. Opening the card resolves its line counts.
pub(super) struct GitPanelCommitHover {
    pub sha: String,
    history_index: Option<usize>,
    pending: VecDeque<String>,
    loading: Option<String>,
    row_hovered: bool,
    card_hovered: bool,
    pub open: bool,
}

/// A SHA hit-tested inside an assistant message: the painted element and byte
/// range anchor its popover, while `sha` is what Git resolves.
#[derive(Clone, Debug)]
pub(super) struct TranscriptCommitHit {
    pub key: crate::md::selection::TextKey,
    pub range: Range<usize>,
    pub sha: String,
}

/// The transcript commit under the pointer, pending or showing its popover.
#[derive(Clone, Debug)]
pub(super) struct TranscriptCommitHover {
    pub key: crate::md::selection::TextKey,
    pub range: Range<usize>,
    pub sha: String,
    pub open: bool,
}

/// Metadata for a SHA mentioned by the transcript. `Ready` entries render the
/// same card the Git panel's commit rows use.
pub(super) enum TranscriptCommitDetail {
    Loading,
    Ready(CommitEntry, std::path::PathBuf),
    Failed(SharedString),
}

/// Mouse-down on a transcript SHA, held until mouse-up proves it was a click
/// rather than the start of a text selection.
#[derive(Clone, Debug)]
pub(super) struct TranscriptCommitPress {
    pub key: crate::md::selection::TextKey,
    pub range: Range<usize>,
    pub sha: String,
    pub position: Point<Pixels>,
}

/// The "Discard Changes" confirmation's target — the path, and whether the
/// row was untracked, so the modal can say it deletes the file outright.
pub(super) struct GitPanelDiscard {
    pub path: String,
    pub untracked: bool,
}

/// The open commit view's state. While set, the panel slot expands to fill
/// the workspace: the diff in the main area and the file tree in Git.
pub(super) struct GitPanelCommitDiff {
    request_id: Uuid,
    /// The original reference so a transcript lookup can still update
    /// the title after resolving an abbreviated hash.
    pub requested_sha: String,
    pub sha: String,
    pub workspace: PathBuf,
    pub subject: String,
    pub body: String,
    pub state: GitPanelCommitDiffState,
    pub list_state: ListState,
    /// Original snapshot line indexes currently exposed by the virtual list.
    pub visible_line_indexes: Vec<usize>,
    pub collapsed_files: HashSet<usize>,
    pub scrollbar: Rc<ScrollbarState>,
    pub body_scroll: ScrollHandle,
    pub body_scrollbar: Rc<ScrollbarState>,
    /// File-tree state for the panel's upper section: which directories are
    /// expanded and which file the diff is anchored to.
    pub expanded_paths: HashSet<String>,
    pub selected_file: Option<usize>,
    pub tree_scroll: ScrollHandle,
    pub tree_scrollbar: Rc<ScrollbarState>,
}

pub(super) enum GitPanelCommitDiffState {
    Loading,
    Ready(Arc<ReviewDiffSnapshot>),
    Failed(String),
}

impl GitPanelCommitDiffState {
    fn snapshot(&self) -> Option<&Arc<ReviewDiffSnapshot>> {
        match self {
            Self::Ready(snapshot) => Some(snapshot),
            _ => None,
        }
    }
}

/// Which lane a log row's graph cell draws: worktree commits sit on the
/// accent lane; the merge-base row steps out to the indented base lane that
/// the rest of the history follows.
#[derive(Clone, Copy, PartialEq)]
enum CommitLane {
    /// The log's newest commit — its lane begins at the dot; nothing exits
    /// the row's top edge.
    Head,
    Worktree,
    /// Shared history starts at HEAD, without a worktree-lane connector.
    BaseHead,
    /// The merge-base row: the worktree lane curves off onto the base lane's
    /// dot, which the base lane continues down from.
    FirstBase,
    Base,
}

/// Graph-cell geometry: the lane center lines inside the gutter and the cell
/// width. The 1px strokes and 6px dots hang off a lane's center equally.
const COMMIT_LANE_WORKTREE: f32 = 5.5;
const COMMIT_LANE_BASE: f32 = 13.5;
const COMMIT_GRAPH_WIDTH: f32 = 18.0;
const COMMIT_DOT_SIZE: f32 = 6.0;

/// The merge-base row's connector: the worktree lane arcs right and lands on
/// the base lane's dot at the row's midline. Painted as a path so the handoff
/// is a real curve rather than an orthogonal jog.
fn commit_graph_curve(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let left = bounds.origin.x;
            let top = bounds.origin.y;
            let mid = bounds.size.height / 2.0;
            let mut builder = PathBuilder::stroke(px(1.0));
            builder.move_to(point(left + px(COMMIT_LANE_WORKTREE), top));
            builder.cubic_bezier_to(
                point(left + px(COMMIT_LANE_BASE), top + mid),
                point(left + px(COMMIT_LANE_WORKTREE), top + mid * 0.5),
                point(left + px(COMMIT_LANE_BASE), top + mid * 0.5),
            );
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn commit_graph_cell(lane: CommitLane, theme: &Theme) -> Div {
    let line = theme.border_strong;
    let (circle_x, circle_color) = match lane {
        CommitLane::Head | CommitLane::Worktree => (COMMIT_LANE_WORKTREE, theme.accent),
        CommitLane::BaseHead | CommitLane::FirstBase | CommitLane::Base => {
            (COMMIT_LANE_BASE, theme.text_ghost)
        }
    };
    let mid = GIT_PANEL_COMMIT_ROW_HEIGHT / 2.0;
    let mut cell = div()
        .flex_none()
        .w(px(COMMIT_GRAPH_WIDTH))
        .h_full()
        .relative();
    let vertical = |x: f32, top: f32, bottom: f32| {
        div()
            .absolute()
            .left(px(x - 0.5))
            .top(px(top))
            .bottom(px(bottom))
            .w(px(1.0))
            .bg(line)
    };
    match lane {
        CommitLane::Head => {
            cell = cell.child(vertical(COMMIT_LANE_WORKTREE, mid, 0.0));
        }
        CommitLane::Worktree => {
            cell = cell.child(vertical(COMMIT_LANE_WORKTREE, 0.0, 0.0));
        }
        CommitLane::BaseHead => {
            cell = cell.child(vertical(COMMIT_LANE_BASE, mid, 0.0));
        }
        CommitLane::FirstBase => {
            cell = cell
                .child(commit_graph_curve(line))
                .child(vertical(COMMIT_LANE_BASE, mid, 0.0));
        }
        CommitLane::Base => {
            cell = cell.child(vertical(COMMIT_LANE_BASE, 0.0, 0.0));
        }
    }
    cell.child(
        div()
            .absolute()
            .left(px(circle_x - COMMIT_DOT_SIZE / 2.0))
            .top(px(mid - COMMIT_DOT_SIZE / 2.0))
            .w(px(COMMIT_DOT_SIZE))
            .h(px(COMMIT_DOT_SIZE))
            .rounded_full()
            .bg(circle_color),
    )
}

impl Waku {
    /// The Git icon button. It sits left of the right-panel toggle wherever
    /// that toggle renders: the main top bar, the right panel's header, and
    /// the Git panel's own.
    pub(super) fn render_git_panel_toggle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("toggle-git-panel")
            .w(px(26.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .hover(|element| element.bg(theme.overlay))
            .active(|element| element.bg(theme.overlay_strong))
            .child(icon("icons/git-branch.svg", 14.0, theme.text_tertiary))
            .tooltip(|window, cx| {
                Tooltip::new(tr!("git_panel.toggle"))
                    .action(&ToggleGitPanel)
                    .build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.set_git_panel_visible(true, window, cx);
            }))
    }

    pub(super) fn toggle_git_panel_action(
        &mut self,
        _: &ToggleGitPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git_tab_visible = self.git_tab_visible();
        let panel_had_focus = self.right_panel_focus.contains_focused(window, cx);
        if git_tab_visible || (self.git_panel_visible && panel_had_focus) {
            if git_tab_visible {
                self.set_right_panel_visible(false, cx);
            } else {
                self.set_git_panel_visible(false, window, cx);
            }
            if panel_had_focus {
                self.focus_after_git_panel(window, cx);
            }
            return;
        }
        self.set_git_panel_visible(true, window, cx);
    }

    /// Reveal and focus the Git tab, or dismiss the standalone Git panel
    /// restored from older layouts.
    pub(super) fn set_git_panel_visible(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if visible && (!self.state.git_panel_enabled || !self.git_panel_owner_allowed()) {
            return;
        }
        if visible {
            if self.git_panel_visible {
                window.focus(&self.right_panel_focus, cx);
                return;
            }
            self.open_right_panel_surface(RightPanelSurface::Git, cx);
            if self.active_right_panel_surface() != Some(&RightPanelSurface::Git) {
                return;
            }
            if self.git_panel.is_none() {
                self.open_git_panel(window, cx);
            }
            self.right_panel_pending_focus = Some(self.right_panel_focus.clone());
            self.analytics
                .track(crate::analytics::Event::GitPanelOpened);
        } else if self.git_panel_visible {
            self.close_git_panel_state();
            self.right_panel_slide = self.begin_panel_slide(self.right_panel_rendered_width, cx);
            self.persist_panel_layout();
        }
        cx.notify();
    }

    fn git_tab_visible(&self) -> bool {
        self.right_panel_content_visible()
            && self.active_right_panel_surface() == Some(&RightPanelSurface::Git)
    }

    pub(super) fn git_tab_focus(&self, cx: &mut App) -> FocusHandle {
        self.transcript_control_focus("git-panel-content", cx)
    }

    pub(super) fn git_commit_overview_focus(&self, cx: &mut App) -> FocusHandle {
        self.transcript_control_focus("git-commit-overview", cx)
    }

    fn focus_after_git_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_commit_overview_visible() {
            let focus = self.git_commit_overview_focus(cx);
            window.focus(&focus, cx);
        } else if let Some(terminal) = self
            .selected_terminal
            .and_then(|id| self.right_panel_terminals.get(&id))
        {
            let focus = terminal.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        } else if self.composer_mounted() {
            self.refocus_composer(window, cx);
        }
    }

    pub(super) fn git_commit_overview_visible(&self) -> bool {
        self.git_panel_commit_diff.is_some()
            && self.state.git_panel_enabled
            && !self.big_picture.is_open()
            && (self.git_panel_visible
                || self.right_panel_surfaces.contains(&RightPanelSurface::Git))
    }

    /// Dismiss the Git panel wherever the right panel takes the slot — its
    /// toggle, a surface reveal, or a session restore — so the two never
    /// share it.
    pub(super) fn close_git_panel_state(&mut self) {
        self.git_panel_visible = false;
        self.clear_git_panel_contents();
    }

    fn clear_git_panel_contents(&mut self) {
        self.git_panel = None;
        self.git_panel_file_diffs.clear();
        self.git_panel_hover = None;
        self.git_panel_commit_hover = None;
        self.git_panel_sync_conflict = None;
        self.git_panel_unstaged_prompt = false;
        self.git_panel_land_prompt = None;
        self.git_panel_commit_diff = None;
        self.git_panel_discard_prompt = None;
    }

    /// Whether the right-side slot is occupied by either panel — used by the
    /// header's traffic-light controls and the slot's width math.
    pub(super) fn right_panel_slot_visible(&self) -> bool {
        self.right_panel_content_visible() || self.git_panel_visible
    }

    /// A deliverable preview or the Boss brain page owns the main column,
    /// so the parked boss chat panel must not occupy the right-side slot
    /// until that surface is left.
    pub(super) fn right_panel_content_visible(&self) -> bool {
        self.right_panel_visible && self.right_panel_permitted_on_main_screen()
    }

    pub(super) fn right_panel_permitted_on_main_screen(&self) -> bool {
        matches!(
            self.right_panel_live_owner,
            RightPanelOwner::ProjectFiles(_)
        ) || (self.live_deliverable_page().is_none() && self.boss_ui.page.is_none())
    }

    /// The remembered width of whichever panel owns the slot — the Git
    /// panel's is its own, so a swap slides between the two widths.
    pub(super) fn right_panel_slot_width(&self) -> f32 {
        if self.git_panel_visible {
            self.git_panel_width
        } else if self.live_deliverable_page().is_some() {
            self.boss_deliverable_width
        } else {
            self.right_panel_width
        }
    }

    /// The mutable half of [`Waku::right_panel_slot_width`] — resize drags
    /// write through it.
    pub(super) fn right_panel_slot_width_mut(&mut self) -> &mut f32 {
        if self.git_panel_visible {
            &mut self.git_panel_width
        } else if self.live_deliverable_page().is_some() {
            &mut self.boss_deliverable_width
        } else {
            &mut self.right_panel_width
        }
    }

    /// Build the panel state for the selected workspace and start the first
    /// snapshot and commit page.
    pub(super) fn open_git_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.standalone_git_panel_terminal().is_some() {
            self.ensure_sidebar_terminal_repo_roots(cx);
        }
        let Some(workspace) = self.resolve_git_panel_workspace(cx) else {
            return;
        };
        let base = self.selected_session_land_base();
        let commit_base = self.selected_session_commit_base();
        let commits_from_base = self.selected_session_commits_from_base();
        let invocation = self.git_panel_invocation();
        let message = cx.new(|cx| {
            TextInput::new(window, cx)
                .multi_line()
                .accessibility_label(tr!("commit.message"))
                .placeholder(tr!("commit.message_placeholder"))
        });
        let search_input = cx.new(|cx| {
            TextInput::new(window, cx)
                .tab_index(0)
                .accessibility_label(tr!("git_panel.search_commits"))
                .placeholder(tr!("git_panel.search_commits"))
        });
        cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Edited)
                && let Some(panel) = this.git_panel.as_mut()
                && panel.commit_search.input == input
            {
                let query = input.read(cx).content().trim().to_owned();
                if query != panel.commit_search.query {
                    panel.commit_search.query = query;
                    this.restart_git_commit_search(Duration::from_millis(180), cx);
                }
            }
        })
        .detach();
        self.git_panel = Some(GitPanelState {
            id: Uuid::new_v4(),
            workspace,
            base,
            invocation,
            message,
            history_maximized: false,
            expand_clean: false,
            snapshot: None,
            snapshot_loading: false,
            error: None,
            commits: Vec::new(),
            commit_previews: HashMap::new(),
            last_page_scroll: px(0.0),
            commit_search: GitCommitSearch::new(search_input),
            commits_loading: false,
            commit_base,
            commits_from_base,
            preview_override: None,
            commits_exhausted: false,
            upstream_expanded: false,
            upstream_commits: Vec::new(),
            upstream_commits_loading: false,
            changes_scroll: ScrollHandle::new(),
            changes_scrollbar: ScrollbarState::new(),
            commits_scroll: ScrollHandle::new(),
            commits_scrollbar: ScrollbarState::new(),
            action_focus: cx.focus_handle(),
            land_focus: cx.focus_handle(),
        });
        self.git_panel_generation = self.git_panel_generation.wrapping_add(1);
        self.refresh_git_panel(cx);
        self.refresh_git_panel_commits(cx);
    }

    /// The selected session's recorded base for landing its worktree.
    fn selected_session_land_base(&self) -> Option<String> {
        if self.boss_git_panel_key().is_some() {
            return None;
        }
        self.selected_session()
            .and_then(|session| match &session.workspace {
                SessionWorkspace::Worktree { base_branch, .. } => base_branch.clone(),
                _ => None,
            })
    }

    /// The selected base for the history list while a task is choosing its
    /// starting branch.
    fn selected_session_commit_base(&self) -> Option<String> {
        if self.boss_git_panel_key().is_some() {
            return None;
        }
        self.selected_session()
            .and_then(|session| match &session.workspace {
                SessionWorkspace::NewWorktree { base_branch }
                | SessionWorkspace::Worktree { base_branch, .. } => base_branch.clone(),
                _ => None,
            })
    }

    /// Whether the visible workspace chooser is still selecting the base for
    /// a new task rather than the checked-out branch of an existing session.
    fn selected_session_commits_from_base(&self) -> bool {
        self.boss_git_panel_key().is_none()
            && self.standalone_git_panel_terminal().is_none()
            && self.selected_session().is_some_and(|session| {
                super::worktrees::workspace_picks_base(&session.workspace, Some(session))
            })
    }

    /// The agent invocation for generated commit messages — the same
    /// probe-derived binary the commit dialog uses.
    fn git_panel_invocation(&self) -> Option<crate::git_commit::AgentInvocation> {
        if self.boss_git_panel_key().is_some() {
            return None;
        }
        let session = self.selected_session()?;
        Some(crate::git_commit::AgentInvocation {
            provider: session.provider,
            binary: self.provider_binary_for_session(session.id, session.provider)?,
            model: self.model_for_session(session).map(str::to_owned),
            reasoning_effort: session.reasoning_effort.clone(),
        })
    }

    pub(super) fn standalone_git_panel_terminal(&self) -> Option<Uuid> {
        let RightPanelOwner::Terminal(terminal_id) = self.active_right_panel_owner() else {
            return None;
        };
        self.terminal_records
            .get(&terminal_id)
            .filter(|record| record.session.is_none())
            .map(|_| terminal_id)
    }

    pub(super) fn boss_git_panel_key(&self) -> Option<waku_client::DaemonKey> {
        match self.active_right_panel_owner() {
            RightPanelOwner::Boss(key) if self.boss_ui.page.is_none() => Some(key),
            _ => None,
        }
    }

    pub(super) fn boss_git_project_available(&self, project: &Project) -> bool {
        self.boss_git_panel_key().is_some_and(|key| {
            self.is_composer_project_reference(project)
                && self.daemons.project_owner(project.id) == key
                && self.daemon_key_for_path(&project.path) == key
        })
    }

    pub(super) fn boss_git_project(&self) -> Option<&Project> {
        let key = self.boss_git_panel_key()?;
        let projects = &self.state.projects;
        if let Some(project) = self.boss_ui.git_projects.get(&key).and_then(|id| {
            projects
                .iter()
                .find(|project| project.id == *id && self.boss_git_project_available(project))
        }) {
            return Some(project);
        }
        let state = self.boss_ui.states.get(&key)?;
        let request_employees: HashSet<_> = state
            .chat_requests
            .iter()
            .flat_map(|request| request.employees.iter().copied())
            .collect();
        state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .filter(|employee| request_employees.contains(&employee.session_id))
            .filter_map(|employee| {
                let ticket = employee
                    .ticket
                    .as_ref()
                    .filter(|ticket| !ticket.internal_research)?;
                let project = projects.iter().find(|project| {
                    project.path == Path::new(&ticket.project)
                        && self.boss_git_project_available(project)
                })?;
                Some((employee.created_at, ticket.sequence, project))
            })
            .max_by_key(|(created_at, sequence, _)| (*created_at, *sequence))
            .map(|(_, _, project)| project)
    }

    pub(super) fn select_boss_git_project(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(key) = self.boss_git_panel_key()
            && self
                .state
                .projects
                .iter()
                .any(|project| project.id == id && self.boss_git_project_available(project))
        {
            self.boss_ui.git_projects.insert(key, id);
            self.sync_boss_git_panel(cx);
        }
    }

    pub(super) fn sync_boss_git_panel(&mut self, cx: &mut Context<Self>) {
        if self.boss_git_panel_key().is_none()
            || !(self.git_panel_visible
                || self.right_panel_surfaces.contains(&RightPanelSurface::Git))
        {
            return;
        }
        let workspace = self.boss_git_project().map(|project| &project.path);
        if self.git_panel.as_ref().map(|panel| &panel.workspace) == workspace {
            return;
        }
        let has_workspace = workspace.is_some();
        self.clear_git_panel_contents();
        self.sync_boss_git_review(cx);
        cx.notify();
        if has_workspace {
            let waku = cx.entity();
            let window_handle = self.window_handle;
            cx.defer(move |cx| {
                let _ = window_handle.update(cx, move |_, window, cx| {
                    let _ = waku.update(cx, move |this, cx| {
                        if this.boss_git_panel_key().is_some()
                            && this.git_panel.is_none()
                            && (this.git_panel_visible
                                || this.right_panel_surfaces.contains(&RightPanelSurface::Git))
                        {
                            this.open_git_panel(window, cx);
                            cx.notify();
                        }
                    });
                });
            });
        }
    }

    /// Standalone terminals use the background-resolved repository root.
    /// A confirmed non-repository uses its cwd for the existing empty state;
    /// an unresolved cwd waits for the scan before any Git operations run.
    pub(super) fn resolve_git_panel_workspace(&self, cx: &App) -> Option<PathBuf> {
        if self.boss_git_panel_key().is_some() {
            return self.boss_git_project().map(|project| project.path.clone());
        }
        if let Some(terminal_id) = self.standalone_git_panel_terminal() {
            let cwd = self.terminal_cwd(terminal_id, cx)?;
            return self
                .sidebar_terminal_repo_roots
                .borrow()
                .get(&cwd)
                .map(|root| root.clone().unwrap_or(cwd));
        }
        self.selected_workspace_path().map(Path::to_path_buf)
    }

    /// The selected workspace changed checkouts or its selected base: point the
    /// open panel at the new target and discard results from the old one.
    pub(super) fn sync_git_panel_workspace(&mut self, cx: &mut Context<Self>) {
        if self.boss_git_panel_key().is_some() {
            self.sync_boss_git_panel(cx);
            return;
        }
        let Some(workspace) = self.resolve_git_panel_workspace(cx) else {
            if self.standalone_git_panel_terminal().is_some() {
                self.clear_git_panel_contents();
            }
            return;
        };
        let base = self.selected_session_land_base();
        let commit_base = self.selected_session_commit_base();
        let commits_from_base = self.selected_session_commits_from_base();
        let history_changed = self.git_panel.as_ref().is_some_and(|panel| {
            panel.workspace != workspace
                || panel.commit_base != commit_base
                || panel.commits_from_base != commits_from_base
        });
        if self.git_panel.as_ref().is_none_or(|panel| {
            panel.workspace == workspace
                && panel.base == base
                && panel.commit_base == commit_base
                && panel.commits_from_base == commits_from_base
        }) {
            return;
        }
        let invocation = self.git_panel_invocation();
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        if history_changed {
            panel.commit_search.file = None;
            panel.commit_search.all_refs = false;
            panel.preview_override = None;
        }
        if panel.workspace != workspace {
            panel.history_maximized = false;
            panel.expand_clean = false;
        }
        panel.workspace = workspace;
        panel.base = base;
        panel.commit_base = commit_base;
        panel.commits_from_base = commits_from_base;
        panel.invocation = invocation;
        self.reset_git_panel_target(history_changed, cx);
    }

    fn browse_git_preview(&mut self, id: Uuid, branch: Option<String>, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        if panel.id != id || !panel.commits_from_base || panel.preview_override == branch {
            return;
        }
        panel.preview_override = branch;
        panel.commit_search.all_refs = false;
        self.reset_git_panel_target(true, cx);
    }

    fn reset_git_panel_target(&mut self, history_changed: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        panel.id = Uuid::new_v4();
        panel.upstream_expanded = false;
        self.git_panel_unstaged_prompt = false;
        self.git_panel_land_prompt = None;
        self.git_panel_sync_conflict = None;
        panel.snapshot = None;
        panel.error = None;
        // Fetches in flight for the old checkout are discarded by the id
        // check on landing — clear the flags they would have left set.
        panel.snapshot_loading = false;
        panel.commits_loading = false;
        panel.commits.clear();
        panel.commit_previews.clear();
        panel.last_page_scroll = px(0.0);
        panel.commits_exhausted = false;
        if history_changed {
            panel.commits_scroll = ScrollHandle::new();
            panel.commits_scrollbar = ScrollbarState::new();
        }
        panel.upstream_commits.clear();
        panel.upstream_commits_loading = false;
        self.git_panel_file_diffs.clear();
        self.git_panel_hover = None;
        self.git_panel_commit_hover = None;
        self.git_panel_commit_diff = None;
        self.git_panel_generation = self.git_panel_generation.wrapping_add(1);
        self.refresh_git_panel(cx);
        self.refresh_git_panel_commits(cx);
    }

    /// Re-read the working tree. Superseded fetches cannot land over a newer
    /// panel state because the landing checks the generation arm.
    pub(super) fn refresh_git_panel(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        // A draft can share the local checkout's path. Its status and
        // mutation controls must never be loaded for a base preview.
        if panel.commits_from_base {
            let workspace = panel.workspace.clone();
            if self.branch_snapshots.peek(&workspace).is_none() {
                self.branch_snapshot_for_workspace(&workspace, cx);
            }
            return;
        }
        if panel.snapshot_loading {
            return;
        }
        panel.snapshot_loading = true;
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let base = panel.base.clone();
        self.watch_landing_queue(panel_id, workspace.clone(), cx);
        self.git_panel_generation = self.git_panel_generation.wrapping_add(1);
        let generation = self.git_panel_generation;
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            if let Some(panel) = self.git_panel.as_mut() {
                panel.snapshot_loading = false;
            }
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::InspectGitPanel {
                        cwd: workspace,
                        base,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id || waku.git_panel_generation != generation {
                    return;
                }
                panel.snapshot_loading = false;
                match result {
                    Ok(WorkspaceResult::GitPanel { snapshot }) => {
                        if snapshot.as_ref().is_some_and(|snapshot| {
                            !snapshot.staged.is_empty() || !snapshot.unstaged.is_empty()
                        }) {
                            panel.expand_clean = false;
                        }
                        panel.snapshot = snapshot;
                        panel.error = None;
                        // File previews name the pre-refresh working tree.
                        waku.git_panel_file_diffs.clear();
                        waku.git_panel_hover = None;
                    }
                    Ok(_) => {
                        panel.error = Some(tr!("git_panel.unexpected_result"));
                    }
                    Err(error) => {
                        panel.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Refetch the commits the list already shows — same window, so the
    /// scroll position survives a new commit landing at the top.
    pub(super) fn refresh_git_panel_commits(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let limit = panel.commits.len().max(GIT_PANEL_COMMIT_PAGE);
        let upstream_expanded = panel.upstream_expanded;
        self.fetch_git_panel_commits(0, limit, false, cx);
        if upstream_expanded {
            self.fetch_git_panel_upstream_commits(cx);
        }
        if self
            .git_panel
            .as_ref()
            .is_some_and(|panel| panel.commit_search.active())
        {
            self.restart_git_commit_search(Duration::ZERO, cx);
        }
    }

    /// The upstream section header toggles its list; the first expand fetches
    /// the page, later expands reuse it until the next refresh.
    fn toggle_git_panel_upstream(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        panel.upstream_expanded = !panel.upstream_expanded;
        let fetch = panel.upstream_expanded
            && panel.upstream_commits.is_empty()
            && !panel.upstream_commits_loading;
        cx.notify();
        if fetch {
            self.fetch_git_panel_upstream_commits(cx);
        }
    }

    fn fetch_git_panel_upstream_commits(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        if panel.upstream_commits_loading {
            return;
        }
        panel.upstream_commits_loading = true;
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            if let Some(panel) = self.git_panel.as_mut() {
                panel.upstream_commits_loading = false;
            }
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::ListUpstreamCommits {
                        cwd: workspace,
                        skip: 0,
                        limit: GIT_PANEL_COMMIT_PAGE,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                panel.upstream_commits_loading = false;
                match result {
                    Ok(WorkspaceResult::Commits { entries }) => {
                        panel.upstream_commits = entries;
                    }
                    Ok(_) => {
                        panel.error = Some(tr!("git_panel.unexpected_result"));
                    }
                    Err(error) => {
                        panel.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The commits list scrolled to its end: pull the next page.
    fn ensure_more_git_panel_commits(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        if panel.commits_loading || panel.commits_exhausted || panel.commits.is_empty() {
            return;
        }
        // The scroll handle still describes the previous layout on the first
        // frame after appending. Require new movement before requesting more.
        let scrolled = -panel.commits_scroll.offset().y;
        let max = panel.commits_scroll.max_offset().y;
        if max <= px(0.0) || max - scrolled > px(160.0) {
            panel.last_page_scroll = px(0.0);
            return;
        }
        if scrolled <= panel.last_page_scroll {
            return;
        }
        self.load_more_git_panel_commits(cx);
    }

    fn load_more_git_panel_commits(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        panel.last_page_scroll = -panel.commits_scroll.offset().y;
        let skip = panel.commits.len();
        self.fetch_git_panel_commits(skip, GIT_PANEL_COMMIT_PAGE, true, cx);
    }

    fn fetch_git_panel_commits(
        &mut self,
        skip: usize,
        limit: usize,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        if panel.commits_loading {
            return;
        }
        panel.commits_loading = true;
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let base = panel.history_base();
        let commits_from_base = panel.commits_from_base;
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            if let Some(panel) = self.git_panel.as_mut() {
                panel.commits_loading = false;
            }
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let operation = if commits_from_base {
                        WorkspaceOperation::ListBaseCommits {
                            cwd: workspace,
                            base,
                            skip,
                            limit,
                            metadata_only: Some(true),
                        }
                    } else {
                        WorkspaceOperation::ListCommits {
                            cwd: workspace,
                            skip,
                            limit,
                            metadata_only: Some(true),
                        }
                    };
                    client.request(operation)
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                panel.commits_loading = false;
                match result {
                    Ok(WorkspaceResult::Commits { entries }) => {
                        if panel.commits_from_base {
                            panel.error = None;
                        }
                        panel.commits_exhausted = entries.len() < limit;
                        if append {
                            panel.commits.extend(entries);
                        } else {
                            panel.commits = entries;
                        }
                    }
                    Ok(_) => {
                        panel.error = Some(tr!("git_panel.unexpected_result"));
                    }
                    Err(error) => {
                        panel.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn restart_git_commit_search(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        let search = &mut panel.commit_search;
        search.generation = search.generation.wrapping_add(1);
        search.task = None;
        search.entries.clear();
        search.next_offset = None;
        search.selected = 0;
        search.loading = false;
        search.failed = false;
        search.scroll.set_offset(Point::default());
        self.git_panel_commit_hover = None;
        cx.notify();
        self.fetch_git_commit_search(delay, cx);
    }

    fn fetch_git_commit_search(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let search = &panel.commit_search;
        if !search.active() || search.loading {
            return;
        }
        let panel_id = panel.id;
        let generation = search.generation;
        let workspace = panel.workspace.clone();
        let scope = if let Some(path) = &search.file {
            CommitSearchScope::File { path: path.clone() }
        } else if search.all_refs {
            CommitSearchScope::AllRefs
        } else if panel.commits_from_base {
            CommitSearchScope::Base {
                branch: panel.history_base(),
            }
        } else {
            CommitSearchScope::Head
        };
        let query = search.query.clone();
        let offset = search.next_offset.unwrap_or(0);
        let client = self.workspace_client_for_path(&workspace);
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        let search = &mut panel.commit_search;
        let Some(client) = client else {
            search.failed = true;
            cx.notify();
            return;
        };
        search.loading = true;
        search.failed = false;
        search.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::SearchCommits {
                        cwd: workspace,
                        scope,
                        query,
                        offset,
                    })
                })
                .await;
            let _ = this.update(cx, move |this, cx| {
                let Some(panel) = this.git_panel.as_mut() else {
                    return;
                };
                let search = &mut panel.commit_search;
                if panel.id != panel_id || search.generation != generation {
                    return;
                }
                search.loading = false;
                match result {
                    Ok(WorkspaceResult::CommitSearch {
                        entries,
                        next_offset,
                    }) => {
                        search.entries.extend(entries);
                        search.next_offset = next_offset;
                    }
                    _ => search.failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn show_git_history(
        &mut self,
        file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_git_panel_visible(true, window, cx);
        let Some(panel) = self.git_panel.as_mut() else {
            return;
        };
        let search = &mut panel.commit_search;
        let focus = search.input.read(cx).focus();
        if file.is_some() || search.file.is_some() {
            search.file = file;
            search.input.update(cx, |input, cx| input.clear(cx));
            search.query.clear();
            self.restart_git_commit_search(Duration::ZERO, cx);
        }
        self.right_panel_pending_focus = None;
        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        cx.notify();
    }

    fn focus_git_commit_search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self
            .git_panel
            .as_ref()
            .filter(|panel| panel.commits_from_base || panel.snapshot.is_some())
        else {
            return false;
        };
        window.focus(&panel.commit_search.input.read(cx).focus_handle(cx), cx);
        true
    }

    fn clear_git_commit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self
            .git_panel
            .as_ref()
            .map(|panel| panel.commit_search.input.clone())
        else {
            return;
        };
        if !input.read(cx).content().is_empty() {
            input.update(cx, |input, cx| input.clear(cx));
        } else if let Some(panel) = self.git_panel.as_mut()
            && panel.commit_search.file.take().is_some()
        {
            self.restart_git_commit_search(Duration::ZERO, cx);
        } else {
            cx.propagate();
            return;
        }
        self.focus_git_commit_search(window, cx);
    }

    fn move_git_commit_search_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(search) = self
            .git_panel
            .as_mut()
            .map(|panel| &mut panel.commit_search)
        else {
            return;
        };
        if let Some(next) =
            command_palette::next_selection_index(search.selected, search.entries.len(), delta)
        {
            search.selected = next;
            search.scroll.scroll_to_item(next);
            cx.notify();
        }
    }

    fn confirm_git_commit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.git_panel.as_ref().map(|panel| &panel.commit_search) else {
            return;
        };
        if let Some(entry) = search.entries.get(search.selected).cloned() {
            self.open_git_panel_commit_diff(&entry, window, cx);
        } else if search.failed {
            self.fetch_git_commit_search(Duration::ZERO, cx);
        }
    }

    /// Fetch a file row's hover diff once; a Ready/Failed entry is cached
    /// until the next working-tree refresh clears it.
    fn ensure_git_panel_file_diff(&mut self, path: &str, staged: bool, cx: &mut Context<Self>) {
        let key = (path.to_owned(), staged);
        if self.git_panel_file_diffs.contains_key(&key) {
            return;
        }
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            return;
        };
        self.git_panel_file_diffs
            .insert(key.clone(), GitPanelFileDiff::Loading);
        let path = path.to_owned();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .request(WorkspaceOperation::FileDiff {
                            cwd: workspace.clone(),
                            path,
                            staged,
                        })
                        .map(|result| match result {
                            WorkspaceResult::ReviewDiff { data } => {
                                let attrs = crate::gitattributes::load_for_paths(
                                    &client,
                                    &workspace,
                                    crate::gitattributes::numstat_paths(&data.numstat),
                                );
                                crate::review_diff::parse_collected(
                                    ReviewDiffSource::Unstaged,
                                    &data.numstat,
                                    &data.patch,
                                    data.complete_context,
                                    attrs.as_ref(),
                                )
                            }
                            _ => crate::review_diff::parse_collected(
                                ReviewDiffSource::Unstaged,
                                "",
                                "",
                                true,
                                None,
                            ),
                        })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_ref() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                waku.git_panel_file_diffs.insert(
                    key,
                    match result {
                        Ok(snapshot) => GitPanelFileDiff::Ready {
                            snapshot: Arc::new(snapshot),
                        },
                        Err(error) => {
                            GitPanelFileDiff::Failed(SharedString::from(error.to_string()))
                        }
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Send a changed-file row to the Review surface, staged or unstaged to
    /// match the section the row lives in.
    fn open_git_panel_file_in_review(
        &mut self,
        path: String,
        staged: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git_panel_hover = None;
        self.right_panel_pending_diff_file = Some(path);
        let source = if staged {
            ReviewDiffSource::Staged
        } else {
            ReviewDiffSource::Unstaged
        };
        self.set_right_panel_diff_source(source, cx);
        self.apply_pending_right_panel_diff_file(cx);
        let _ = window;
    }

    /// Point the Review surface's selection at the path the Git panel sent
    /// it. Runs when a snapshot is already loaded, and again from the
    /// snapshot landing when a refresh was needed first.
    pub(super) fn apply_pending_right_panel_diff_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.right_panel_pending_diff_file.clone() else {
            return;
        };
        let Some(index) = self
            .right_panel_diff_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.files.iter().position(|file| file.path == path))
        else {
            return;
        };
        self.right_panel_pending_diff_file = None;
        self.select_right_panel_diff_file(index, cx);
    }

    /// The action button's current job. Sync wins while upstream has commits
    /// the checkout lacks, then commit for a dirty tree, then push.
    fn git_panel_primary(&self) -> GitPanelPrimary {
        let Some(panel) = self.git_panel.as_ref() else {
            return GitPanelPrimary::Unavailable;
        };
        if self.git_panel_operation.is_some()
            || self.git_panel.as_ref().is_some_and(|panel| {
                self.landing_operations
                    .values()
                    .any(|entry| entry.operation.workspace == panel.workspace)
            })
        {
            return GitPanelPrimary::Busy;
        }
        let Some(snapshot) = panel.snapshot.as_ref() else {
            return GitPanelPrimary::Unavailable;
        };
        if snapshot
            .upstream
            .as_ref()
            .is_some_and(|upstream| upstream.behind > 0)
        {
            return GitPanelPrimary::Sync;
        }
        if !snapshot.staged.is_empty() {
            return GitPanelPrimary::Commit;
        }
        if !snapshot.unstaged.is_empty() {
            return GitPanelPrimary::CommitUnstagedPrompt;
        }
        if snapshot.can_push {
            return GitPanelPrimary::Push;
        }
        GitPanelPrimary::Unavailable
    }

    /// The button and Cmd+Enter share this: commit the staged changes, or —
    /// with nothing staged — ask before sweeping the whole worktree in.
    fn run_git_panel_primary(&mut self, cx: &mut Context<Self>) {
        match self.git_panel_primary() {
            GitPanelPrimary::Sync => self.start_git_panel_sync(PullStrategy::Rebase, cx),
            GitPanelPrimary::Commit => self.run_git_panel_commit(false, cx),
            GitPanelPrimary::CommitUnstagedPrompt => {
                self.git_panel_unstaged_prompt = true;
                cx.notify();
            }
            GitPanelPrimary::Push => self.start_git_panel_push(cx),
            GitPanelPrimary::Busy | GitPanelPrimary::Unavailable => {}
        }
    }

    /// Commit staged changes — or, once the nothing-staged prompt confirms,
    /// sweep the whole worktree (`include_unstaged`). A blank message runs
    /// the message generator first and commits with its answer.
    fn run_git_panel_commit(&mut self, include_unstaged: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let message = panel.message.read(cx).content().trim().to_owned();
        if message.is_empty() {
            self.start_git_panel_generate(include_unstaged, cx);
        } else {
            self.start_git_panel_commit(message, include_unstaged, cx);
        }
    }

    fn begin_git_panel_op(
        &mut self,
        pending: GitPanelPending,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, PathBuf)> {
        let workspace = self.git_panel.as_ref()?.workspace.clone();
        self.begin_workspace_op(pending, workspace, cx)
    }

    /// Same guard and bookkeeping as `begin_git_panel_op`, for operations the
    /// panel does not have to be open to start — `/land` runs it from the
    /// composer, the "Sync branch…" picker from its modal.
    pub(super) fn begin_workspace_op(
        &mut self,
        pending: GitPanelPending,
        workspace: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, PathBuf)> {
        if self.git_panel_operation.is_some()
            || self
                .landing_operations
                .values()
                .any(|entry| entry.operation.workspace == workspace)
        {
            return None;
        }
        let id = Uuid::new_v4();
        self.git_panel_operation = Some(GitPanelOperation {
            id,
            workspace: workspace.clone(),
            pending,
            toast_id: None,
            transcript_session: None,
            sync_branch: false,
            sync_branch_name: None,
            base: None,
            archive_follow_up: None,
        });
        cx.notify();
        Some((id, workspace))
    }

    /// Generate a message for the pending commit, then commit with it.
    fn start_git_panel_generate(&mut self, include_unstaged: bool, cx: &mut Context<Self>) {
        let Some(invocation) = self
            .git_panel
            .as_ref()
            .and_then(|panel| panel.invocation.clone())
        else {
            if let Some(panel) = self.git_panel.as_mut() {
                panel.error = Some(tr!("commit.agent_unavailable"));
            }
            cx.notify();
            return;
        };
        let Some((op_id, workspace)) =
            self.begin_git_panel_op(GitPanelPending::Generating { include_unstaged }, cx)
        else {
            return;
        };
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::GenerateCommitMessage {
                        cwd: workspace,
                        include_unstaged,
                        invocation,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    fn start_git_panel_commit(
        &mut self,
        message: String,
        include_unstaged: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((op_id, workspace)) = self.begin_git_panel_op(GitPanelPending::Committing, cx)
        else {
            return;
        };
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::Commit {
                        cwd: workspace,
                        message,
                        include_unstaged,
                        push: false,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    fn start_git_panel_push(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.git_panel.as_ref().map(|panel| panel.workspace.clone()) else {
            return;
        };
        self.start_workspace_push(workspace, cx);
    }

    /// Push `workspace` without the panel being open — the suggestion chip
    /// and the button share this.
    pub(super) fn start_workspace_push(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        self.start_workspace_push_with_follow_up(workspace, None, cx);
    }

    pub(super) fn start_workspace_push_with_follow_up(
        &mut self,
        workspace: PathBuf,
        session_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.push_workspace_with_archive(workspace, session_id, false, cx);
    }

    pub(super) fn push_workspace_with_archive(
        &mut self,
        workspace: PathBuf,
        session_id: Option<Uuid>,
        queued: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::Pushing, workspace, cx)
        else {
            return;
        };
        if let Some(session_id) = session_id {
            let toast_id = self.show_progress_toast(tr!("commit.pushing"), PROGRESS_TOAST_DURATION);
            if let Some(op) = self.git_panel_operation.as_mut() {
                op.toast_id = Some(toast_id);
            }
            self.prepare_push_archive(op_id, session_id, workspace.clone(), None, queued, cx);
        }
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.request(WorkspaceOperation::Push { cwd: workspace }) })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    /// A "Sync branch…" pull's second half: push the commits the upstream
    /// still lacks. The push inherits the picker's origin markers — and its
    /// spinner toast — so the run reports like the pull that started it.
    fn start_sync_branch_push(
        &mut self,
        workspace: PathBuf,
        branch: Option<String>,
        toast_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some((op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::Pushing, workspace, cx)
        else {
            // Unreachable — the pull's op was just retired — but the spinner
            // still has to die if the slot is somehow held.
            self.dismiss_operation_toast(toast_id);
            return;
        };
        if let Some(operation) = self.git_panel_operation.as_mut() {
            operation.sync_branch = true;
            operation.sync_branch_name = branch;
            operation.toast_id = toast_id;
        }
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.request(WorkspaceOperation::Push { cwd: workspace }) })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    /// `git pull --rebase` — or `--no-rebase` when the conflict modal chose
    /// Merge instead. A clean pull just refreshes; a conflicted one leaves
    /// the integration in progress and opens the modal.
    fn start_git_panel_sync(&mut self, strategy: PullStrategy, cx: &mut Context<Self>) {
        let Some(workspace) = self.git_panel.as_ref().map(|panel| panel.workspace.clone()) else {
            return;
        };
        self.start_workspace_sync(workspace, strategy, cx);
    }

    /// `start_git_panel_sync` against an explicit workspace — the suggestion
    /// chip's version, which does not need the panel open.
    pub(super) fn start_workspace_sync(
        &mut self,
        workspace: PathBuf,
        strategy: PullStrategy,
        cx: &mut Context<Self>,
    ) {
        self.start_workspace_sync_inner(workspace, strategy, false, cx);
    }

    pub(super) fn start_workspace_pull_changes(
        &mut self,
        workspace: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.start_workspace_sync_inner(workspace, PullStrategy::Merge, true, cx);
    }

    fn start_workspace_sync_inner(
        &mut self,
        workspace: PathBuf,
        strategy: PullStrategy,
        fast_forward_only: bool,
        cx: &mut Context<Self>,
    ) {
        let pending = if fast_forward_only {
            GitPanelPending::Pulling
        } else {
            GitPanelPending::Syncing(strategy)
        };
        let Some((op_id, workspace)) = self.begin_workspace_op(pending, workspace, cx) else {
            return;
        };
        if fast_forward_only {
            let toast_id =
                self.show_progress_toast(tr!("git_panel.pulling"), PROGRESS_TOAST_DURATION);
            if let Some(operation) = self.git_panel_operation.as_mut() {
                operation.toast_id = Some(toast_id);
            }
        }
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::PullUpstream {
                        cwd: workspace,
                        strategy,
                        fast_forward_only: fast_forward_only.then_some(true),
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn can_land_composer_session(&self) -> bool {
        self.git_panel_operation.is_none()
            && self.composer_session().is_some_and(|session| {
                matches!(&session.workspace, SessionWorkspace::Worktree { .. })
                    && self.workspace_path_for_session(session).is_some()
            })
    }

    pub(super) fn land_changes_action(
        &mut self,
        _: &LandChanges,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.can_land_composer_session() {
            self.settings_page = None;
            self.land_composer_session(PullStrategy::Rebase, cx);
        }
    }

    /// `/land` in the composer: land the session the composer answers to —
    /// the big-picture target while that overlay is open. One transcript row
    /// carries progress and remains as the outcome or conflict receipt.
    pub(super) fn land_composer_session(&mut self, strategy: PullStrategy, cx: &mut Context<Self>) {
        let Some(session) = self.composer_session() else {
            self.show_toast(tr!("git_panel.no_task"));
            return;
        };
        let base = match &session.workspace {
            SessionWorkspace::Worktree { base_branch, .. } => base_branch.clone(),
            // A local checkout has no base to land on — say so plainly
            // instead of letting the daemon's "no base branch" error toast.
            _ => {
                self.show_toast_with_tone(
                    tr!("git_panel.land_local_checkout"),
                    ToastTone::Notice,
                    None,
                );
                return;
            }
        };
        let Some(workspace) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            self.show_toast(tr!("git_panel.no_task"));
            return;
        };
        self.start_git_panel_land(workspace, base, strategy, true, cx);
    }

    /// The panel's land button lands the panel's own workspace and base —
    /// exactly what its snapshot's land target described.
    fn land_git_panel_workspace(&mut self, strategy: PullStrategy, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let workspace = panel.workspace.clone();
        let base = panel.base.clone();
        self.start_git_panel_land(workspace, base, strategy, false, cx);
    }

    /// Rebase `workspace` onto its base — or merge the base in — then
    /// fast-forward the base to the result. A conflict raises the same modal
    /// a conflicted pull does.
    ///
    /// `transcript_progress` keeps composer-started progress and its outcome
    /// in one transcript row. The panel's button uses its own pending label.
    fn start_git_panel_land(
        &mut self,
        workspace: PathBuf,
        base: Option<String>,
        strategy: PullStrategy,
        transcript_progress: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace_client_for_path(&workspace)
            .is_some_and(|client| client.landing_queue_available())
        {
            self.start_queued_landing(workspace, base, strategy, transcript_progress, cx);
            return;
        }
        let Some((op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::Landing, workspace, cx)
        else {
            return;
        };
        if transcript_progress && let Some(session) = self.composer_session_id() {
            let label = base
                .as_ref()
                .map(|base| tr!("git_panel.landing_onto", base = base))
                .unwrap_or_else(|| tr!("git_panel.landing"));
            self.start_landing_transcript(session, op_id, label);
            if let Some(operation) = self.git_panel_operation.as_mut() {
                operation.transcript_session = Some(session);
            }
        }
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        let task = self
            .git_panel_operation
            .as_ref()
            .and_then(|operation| operation.transcript_session)
            .or_else(|| self.journal_session_for_workspace(&workspace))
            .unwrap_or_default();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request_for_session(
                        task,
                        WorkspaceOperation::Land {
                            cwd: workspace,
                            base,
                            strategy,
                        },
                    )
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    /// `git rebase --onto <base> <onto>` in `workspace` — the "Change base
    /// branch" palette pick. `onto` is the session's recorded old base; the
    /// daemon falls back to the merge-base when it is absent or stale. A
    /// stopped run raises the same modal a conflicted land does.
    ///
    /// `progress_toast` raises a spinner toast that resolves to the outcome —
    /// how the palette reports, where no button shows the pending label.
    /// `check_clean` reports uncommitted changes before starting the rebase.
    pub(super) fn start_git_panel_rebase(
        &mut self,
        workspace: PathBuf,
        base: String,
        onto: Option<String>,
        strategy: PullStrategy,
        progress_toast: bool,
        check_clean: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::Rebasing, workspace, cx)
        else {
            return;
        };
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        if progress_toast {
            let toast_id = self.show_progress_toast(
                tr!("git_panel.rebasing_onto", base = base.clone()),
                PROGRESS_TOAST_DURATION,
            );
            if let Some(operation) = self.git_panel_operation.as_mut() {
                operation.toast_id = Some(toast_id);
            }
            cx.notify();
        }
        let dirty_message = tr!("git_panel.rebase_worktree_dirty");
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rebase = WorkspaceOperation::RebaseOnto {
                        cwd: workspace.clone(),
                        base,
                        onto,
                        strategy,
                    };
                    if check_clean {
                        match client.request(WorkspaceOperation::InspectCheckoutStatus {
                            cwd: workspace,
                            base: None,
                        }) {
                            Ok(WorkspaceResult::CheckoutStatus {
                                status: Some(status),
                            }) if status.uncommitted_changes => {
                                Err(anyhow::anyhow!("{}", dirty_message))
                            }
                            Ok(WorkspaceResult::CheckoutStatus { .. }) => client.request(rebase),
                            Ok(_) => Err(anyhow::anyhow!(
                                "the daemon returned an invalid checkout status response"
                            )),
                            Err(error) => Err(error),
                        }
                    } else {
                        client.request(rebase)
                    }
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    /// Merge instead: leave the stopped rebase, then re-integrate as a merge
    /// — `pull --no-rebase` for a conflicted pull, `git merge <base>` inside
    /// the worktree for a land, which keeps the conflicts where the agent
    /// can resolve them and still lets the base fast-forward afterward.
    fn git_panel_merge_instead(&mut self, cx: &mut Context<Self>) {
        let Some(conflict) = self.git_panel_sync_conflict.take() else {
            return;
        };
        // A picker-origin conflict that stops the merge retry too still
        // resolves in a fresh chat on the checkout.
        let sync_branch = matches!(&conflict, SyncConflict::Pull { new_chat: true, .. });
        let Some((mut op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::AbortingSync, conflict.workspace(), cx)
        else {
            return;
        };
        if let Some(operation) = self.git_panel_operation.as_mut() {
            operation.sync_branch = sync_branch;
            if let SyncConflict::Land {
                transcript: Some((session, message)),
                ..
            } = &conflict
            {
                operation.id = *message;
                operation.transcript_session = Some(*session);
                operation.pending = GitPanelPending::Landing;
                op_id = *message;
            }
        }
        if let SyncConflict::Land {
            transcript: Some((session, message)),
            base,
            ..
        } = &conflict
        {
            self.update_landing_transcript(
                *session,
                *message,
                tr!("git_panel.landing_onto", base = base),
                None,
                false,
            );
        }
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        let task = self
            .git_panel_operation
            .as_ref()
            .and_then(|operation| operation.transcript_session)
            .or_else(|| self.journal_session_for_workspace(&workspace))
            .unwrap_or_default();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .request(WorkspaceOperation::AbortSync {
                            cwd: workspace.clone(),
                        })
                        .and_then(|_| match conflict {
                            SyncConflict::Pull { .. } => {
                                client.request(WorkspaceOperation::PullUpstream {
                                    cwd: workspace,
                                    strategy: PullStrategy::Merge,
                                    fast_forward_only: None,
                                })
                            }
                            SyncConflict::Land { base, .. } => client.request_for_session(
                                task,
                                WorkspaceOperation::Land {
                                    cwd: workspace,
                                    base: Some(base),
                                    strategy: PullStrategy::Merge,
                                },
                            ),
                            SyncConflict::Rebase { base, .. } => {
                                client.request(WorkspaceOperation::RebaseOnto {
                                    cwd: workspace,
                                    base,
                                    onto: None,
                                    strategy: PullStrategy::Merge,
                                })
                            }
                        })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    fn git_panel_abort_sync(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .git_panel_sync_conflict
            .take()
            .map(|conflict| conflict.workspace())
        else {
            return;
        };
        let Some((op_id, workspace)) =
            self.begin_workspace_op(GitPanelPending::AbortingSync, workspace, cx)
        else {
            return;
        };
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.finish_git_panel_op(
                op_id,
                Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                cx,
            );
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.request(WorkspaceOperation::AbortSync { cwd: workspace }) },
                )
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_git_panel_op(op_id, result, cx);
            });
        })
        .detach();
    }

    /// The conflict modal's Resolve in chat: paste the resolution prompt
    /// into the composer for the user to send — a pull completes with
    /// `rebase --continue`, a land still owes the base its fast-forward
    /// afterward. A conflict the "Sync branch…" picker raised resolves in a
    /// fresh chat rooted at the checkout it was syncing — that worktree is
    /// not necessarily the selected task's.
    fn git_panel_resolve_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflict) = self.git_panel_sync_conflict.take() else {
            return;
        };
        let new_chat_workspace = match &conflict {
            SyncConflict::Land { workspace, .. } => {
                if let Some(task) = self.land_workspace_session(workspace) {
                    self.select_session(task, cx);
                    None
                } else {
                    Some(workspace.clone())
                }
            }
            SyncConflict::Pull {
                workspace,
                new_chat: true,
                ..
            } => Some(workspace.clone()),
            _ => None,
        };
        let prompt = sync_conflict_prompt(&conflict);
        // Handing a stopped base-change rebase to chat commits to the new
        // base: the agent finishes the rebase there, so the recorded base
        // follows now rather than waiting on an unobservable `--continue`.
        if let SyncConflict::Rebase {
            base, workspace, ..
        } = &conflict
        {
            self.set_workspace_base_branch(workspace, base, cx);
        }
        if let Some(workspace) = new_chat_workspace {
            self.create_conflict_resolution_task(workspace, cx);
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
        self.composer
            .update(cx, |composer, cx| composer.insert_text(&prompt, cx));
        self.schedule_composer_draft_save(cx);
        cx.notify();
    }

    /// The `auto_resolve_in_chat` form of Resolve in chat: every conflict —
    /// not only the picker's — sends the resolution prompt automatically.
    /// A landing uses the worktree's owning task when available so its agent
    /// can finish through the task-scoped CLI. Other conflicts open a fresh
    /// chat on the checkout.
    pub(super) fn auto_resolve_sync_conflict(
        &mut self,
        conflict: SyncConflict,
        cx: &mut Context<Self>,
    ) {
        if matches!(conflict, SyncConflict::Land { .. })
            && self.send_land_conflict_to_chat(&conflict, false, cx)
        {
            return;
        }
        let workspace = conflict.workspace();
        let prompt = sync_conflict_prompt(&conflict);
        if let SyncConflict::Rebase { base, .. } = &conflict {
            self.set_workspace_base_branch(&workspace, base, cx);
        }
        let session_id = self.create_conflict_resolution_task(workspace, cx);
        if let Some(submission) = self.submission_with_attachments(&prompt, cx) {
            self.submit_composer_submission_to(session_id, submission, cx);
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.insert_text(&prompt, cx));
        self.schedule_composer_draft_save(cx);
        cx.notify();
    }

    /// The `auto_resolve_land_conflicts` path around the conflict modal:
    /// send the same resolution prompt Resolve in chat pastes to the
    /// session that owns the stopped integration's workspace — queued
    /// behind a running turn like any follow-up. `false` when no session
    /// owns it, so the caller can raise the modal instead.
    fn send_land_conflict_to_chat(
        &mut self,
        conflict: &SyncConflict,
        show_toast: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let (base, workspace, toast) = match conflict {
            SyncConflict::Land {
                base, workspace, ..
            } => (
                base,
                workspace,
                tr!("git_panel.auto_resolving_in_chat", base = base.clone()),
            ),
            SyncConflict::Rebase {
                base, workspace, ..
            } => (
                base,
                workspace,
                tr!(
                    "git_panel.auto_resolving_rebase_in_chat",
                    base = base.clone()
                ),
            ),
            SyncConflict::Pull { .. } => return false,
        };
        let Some(session_id) = self.land_workspace_session(workspace) else {
            return false;
        };
        let prompt = sync_conflict_prompt(conflict);
        self.submit_composer_submission_to(session_id, ComposerSubmission::plain(prompt), cx);
        if matches!(conflict, SyncConflict::Rebase { .. }) {
            self.set_workspace_base_branch(workspace, base, cx);
        }
        if show_toast {
            self.show_toast(toast);
        }
        true
    }

    /// The session whose checkout a land ran in — the selected one first,
    /// then any started session bound to the path. An unstarted session
    /// cannot have produced land output, and a quarantined one cannot take
    /// the prompt.
    fn land_workspace_session(&self, workspace: &Path) -> Option<Uuid> {
        let owns = |session: &AgentSession| {
            session.has_started()
                && !session.quarantined
                && self.workspace_path_for_session(session) == Some(workspace)
        };
        self.state
            .selected_session
            .and_then(|id| self.state.sessions.iter().find(|session| session.id == id))
            .filter(|session| owns(session))
            .or_else(|| self.state.sessions.iter().find(|session| owns(session)))
            .map(|session| session.id)
    }

    /// The `auto_commit_reminder_on_land` follow-up to an `AlreadyLanded`
    /// outcome. Check the checkout on its owning daemon before prompting:
    /// an empty land alone does not mean there are uncommitted changes.
    fn remind_land_session_to_commit(&mut self, workspace: &Path, cx: &mut Context<Self>) {
        let Some(client) = self.workspace_client_for_path(workspace) else {
            return;
        };
        let workspace = workspace.to_path_buf();
        cx.spawn(async move |waku, cx| {
            let status_workspace = workspace.clone();
            let status = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::InspectCheckoutStatus {
                        cwd: status_workspace,
                        base: None,
                    })
                })
                .await;
            if !matches!(
                status,
                Ok(WorkspaceResult::CheckoutStatus {
                    status: Some(status)
                }) if status.uncommitted_changes
            ) {
                return;
            }
            let _ = waku.update(cx, |waku, cx| {
                waku.remind_dirty_land_session_to_commit(&workspace, cx);
            });
        })
        .detach();
    }

    fn remind_dirty_land_session_to_commit(&mut self, workspace: &Path, cx: &mut Context<Self>) {
        let Some(session_id) = self.land_workspace_session(workspace) else {
            return;
        };
        let names_commit = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.messages.last())
            .is_some_and(|message| {
                // Judge the text the provider saw — a chip label like
                // `session:abcdef1` is chrome, not a cited commit.
                crate::md::render::contains_commit_reference(&composer::atom_payload_content(
                    message.visible_content(),
                    &message.atoms,
                )) || matches!(
                    &message.notice,
                    Some(TranscriptNotice::Landed { commits, .. }) if !commits.is_empty()
                )
            });
        if names_commit {
            return;
        }
        self.submit_composer_submission_to(
            session_id,
            ComposerSubmission::plain(tr!("git_panel.already_landed_commit_prompt")),
            cx,
        );
    }

    /// Every panel operation lands here: drop the pending marker, apply the
    /// result to the panel that asked for it, and refresh what moved.
    pub(super) fn finish_git_panel_op(
        &mut self,
        op_id: Uuid,
        result: Result<WorkspaceResult, anyhow::Error>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut op) = self
            .git_panel_operation
            .take_if(|operation| operation.id == op_id)
            .or_else(|| {
                self.landing_operations
                    .remove(&op_id)
                    .map(|entry| entry.operation)
            })
        else {
            return;
        };
        if let Some(session) = op.transcript_session {
            let (content, notice) = landing::landing_transcript_outcome(&result);
            self.update_landing_transcript(session, op.id, content, notice, true);
        }
        // Undo also cancels the archive carried by any later retry.
        let offered_archive = op.archive_follow_up.is_some();
        op.archive_follow_up = op
            .archive_follow_up
            .filter(|follow| follow.current(&self.sidebar_intents));
        if op.archive_follow_up.is_some() {
            let pushed = matches!(
                (&op.pending, &result),
                (GitPanelPending::Pushing, Ok(WorkspaceResult::Ack))
                    | (
                        GitPanelPending::PushingBase,
                        Ok(WorkspaceResult::PushBase {
                            outcome: waku_client::git::PushBaseOutcome::Pushed { .. }
                                | waku_client::git::PushBaseOutcome::UpToDate { .. }
                        })
                    )
            );
            self.finish_push_archive_follow_up(&op, pushed, cx);
        }
        let daemon_records_landing = matches!(op.pending, GitPanelPending::Landing)
            && self
                .workspace_client_for_path(&op.workspace)
                .is_some_and(|client| client.landing_receipts_available());
        let same_panel = self
            .git_panel
            .as_ref()
            .is_some_and(|panel| panel.workspace == op.workspace);
        // Message generation is a step toward a commit, not a user-facing
        // action — its follow-up commit op lands here separately.
        let action = match op.pending {
            GitPanelPending::Committing => Some("commit"),
            GitPanelPending::Pushing => Some("push"),
            GitPanelPending::PushingBase => Some("push_base"),
            GitPanelPending::SyncingBase => Some("sync_base"),
            GitPanelPending::Syncing(_) | GitPanelPending::Pulling => Some("sync"),
            GitPanelPending::Landing => Some("land"),
            GitPanelPending::Rebasing => Some("rebase"),
            GitPanelPending::AbortingSync => Some("abort_sync"),
            GitPanelPending::Generating { .. } => None,
        };
        let outcome = match &result {
            Err(_) => Some("failed"),
            Ok(WorkspaceResult::CommitMessage { .. }) => None,
            Ok(WorkspaceResult::Pull {
                outcome: PullOutcome::Conflict { .. },
            })
            | Ok(WorkspaceResult::SyncBase {
                outcome: PullOutcome::Conflict { .. },
                ..
            })
            | Ok(WorkspaceResult::Land {
                outcome: LandOutcome::Conflict { .. },
            })
            | Ok(WorkspaceResult::Rebase {
                outcome: RebaseOutcome::Conflict { .. },
            }) => Some("conflict"),
            Ok(_) => Some("completed"),
        };
        if let (Some(action), Some(outcome)) = (action, outcome) {
            self.analytics
                .track(crate::analytics::Event::GitActionFinished { action, outcome });
        }
        if result.is_ok()
            && let Some(action) = journal_git_action(&op.pending)
        {
            let session = self.journal_session_for_workspace(&op.workspace);
            self.record_action(session, action);
        }
        match result {
            Ok(WorkspaceResult::CommitMessage { message }) => {
                if let GitPanelPending::Generating { include_unstaged } = op.pending
                    && same_panel
                    && let Some(panel) = self.git_panel.as_mut()
                {
                    panel.error = None;
                    let message = message.clone();
                    panel
                        .message
                        .update(cx, |input, cx| input.set_content(message.clone(), cx));
                    self.start_git_panel_commit(message, include_unstaged, cx);
                }
                cx.notify();
            }
            Ok(WorkspaceResult::Pull {
                outcome: PullOutcome::Conflict { in_progress, files },
            }) => {
                self.dismiss_operation_toast(op.toast_id);
                self.git_panel_conflict_files_scroll
                    .set_offset(gpui::Point::default());
                let conflict = SyncConflict::Pull {
                    in_progress,
                    workspace: op.workspace.clone(),
                    files,
                    new_chat: op.sync_branch,
                };
                if self.state.auto_resolve_in_chat {
                    // The setting trades the modal for a chat that starts on
                    // its own — one rooted at the conflicted checkout.
                    self.auto_resolve_sync_conflict(conflict, cx);
                } else {
                    self.git_panel_sync_conflict = Some(conflict);
                }
                self.invalidate_workspace_queries(cx);
                cx.notify();
            }
            Ok(WorkspaceResult::Land { outcome }) => match outcome {
                LandOutcome::Conflict {
                    base,
                    in_progress,
                    files,
                } => {
                    // The conflict modal carries the stopped state — retire
                    // the run's spinner rather than leave it behind the scrim.
                    self.dismiss_operation_toast(op.toast_id);
                    self.git_panel_conflict_files_scroll
                        .set_offset(gpui::Point::default());
                    let conflict = SyncConflict::Land {
                        in_progress,
                        base,
                        workspace: op.workspace.clone(),
                        files,
                        transcript: op.transcript_session.map(|session| (session, op.id)),
                    };
                    // The job result can arrive before the daemon's task
                    // projection. Apply the marker before starting a turn
                    // locally so that turn preserves it too.
                    if let Some(task) = op
                        .transcript_session
                        .or_else(|| self.journal_session_for_workspace(&op.workspace))
                        && let Some(session) = self.state.sessions.iter_mut().find(|s| s.id == task)
                    {
                        session.record_land_conflict();
                        if !daemon_records_landing {
                            self.state.mark_session_dirty(task);
                            self.save();
                        }
                    }
                    // The land-specific setting wins first — it hands the
                    // conflict to the session that owns the worktree. The
                    // broader sync setting can also hand off the conflict.
                    let sent_to_owner = self.state.auto_resolve_land_conflicts
                        && self.send_land_conflict_to_chat(
                            &conflict,
                            op.transcript_session.is_none(),
                            cx,
                        );
                    if !sent_to_owner {
                        if self.state.auto_resolve_in_chat {
                            // Same trade as a pull conflict: the modal gives
                            // way to a chat that starts resolving on its own.
                            self.auto_resolve_sync_conflict(conflict, cx);
                        } else {
                            self.git_panel_sync_conflict = Some(conflict);
                        }
                    }
                    self.invalidate_workspace_queries(cx);
                    cx.notify();
                }
                LandOutcome::Landed {
                    base,
                    commits,
                    ahead,
                } => {
                    if op.transcript_session.is_none() {
                        self.settle_operation_toast(
                            op.toast_id,
                            tr!("git_panel.landed", base = base),
                            ToastTone::Success,
                        );
                    }
                    let save_notices = self.record_landed_transcript_notice(
                        &op.workspace,
                        &base,
                        commits,
                        ahead,
                        op.transcript_session,
                    );
                    let save_markers = self.mark_workspace_sessions_landed(
                        &op.workspace,
                        daemon_records_landing,
                        cx,
                    );
                    if save_notices || save_markers {
                        self.save();
                    }
                    if let Some(session_id) = self.journal_session_for_workspace(&op.workspace) {
                        self.set_action_follow_up(session_id, "push-base", Some(base.clone()));
                        cx.notify();
                    }
                    // The base moved — every landed notice's push answer is
                    // stale, selected workspace or not.
                    self.invalidate_base_push_state(&op.workspace);
                    self.invalidate_workspace_queries(cx);
                    self.refresh_git_panel(cx);
                    self.refresh_git_panel_commits(cx);
                }
                LandOutcome::AlreadyLanded { base } => {
                    if op.transcript_session.is_none() {
                        self.settle_operation_toast(
                            op.toast_id,
                            tr!("git_panel.already_landed", base = base),
                            ToastTone::Notice,
                        );
                    }
                    if self.mark_workspace_sessions_landed(
                        &op.workspace,
                        daemon_records_landing,
                        cx,
                    ) {
                        self.save();
                    }
                    if self.state.auto_commit_reminder_on_land {
                        self.remind_land_session_to_commit(&op.workspace, cx);
                    }
                    self.invalidate_workspace_queries(cx);
                }
            },
            Ok(WorkspaceResult::Rebase { outcome }) => match outcome {
                RebaseOutcome::Conflict {
                    base,
                    in_progress,
                    files,
                } => {
                    self.dismiss_operation_toast(op.toast_id);
                    self.git_panel_conflict_files_scroll
                        .set_offset(gpui::Point::default());
                    let conflict = SyncConflict::Rebase {
                        in_progress,
                        base,
                        workspace: op.workspace.clone(),
                        files,
                    };
                    let sent_to_owner = self.state.auto_resolve_land_conflicts
                        && self.send_land_conflict_to_chat(
                            &conflict,
                            op.transcript_session.is_none(),
                            cx,
                        );
                    if !sent_to_owner {
                        if self.state.auto_resolve_in_chat {
                            self.auto_resolve_sync_conflict(conflict, cx);
                        } else {
                            self.git_panel_sync_conflict = Some(conflict);
                        }
                    }
                    self.invalidate_workspace_queries(cx);
                    cx.notify();
                }
                RebaseOutcome::Rebased { base } => {
                    self.settle_operation_toast(
                        op.toast_id,
                        tr!("git_panel.rebased_onto", base = base),
                        ToastTone::Success,
                    );
                    self.set_workspace_base_branch(&op.workspace, &base, cx);
                    self.invalidate_workspace_queries(cx);
                    self.refresh_git_panel(cx);
                    self.refresh_git_panel_commits(cx);
                }
            },
            Ok(WorkspaceResult::PushBase { outcome }) => {
                self.finish_push_base(&op, outcome, cx);
            }
            Ok(WorkspaceResult::SyncBase { checkout, outcome }) => {
                self.finish_sync_base(&op, checkout, outcome, cx);
            }
            Ok(result) => {
                if op.pending == GitPanelPending::Pushing
                    && offered_archive
                    && matches!(result, WorkspaceResult::Ack)
                {
                    self.settle_operation_toast(
                        op.toast_id,
                        tr!("commit.pushed"),
                        ToastTone::Success,
                    );
                }
                if op.pending == GitPanelPending::Pulling {
                    self.settle_operation_toast(
                        op.toast_id,
                        tr!("git_panel.pulled"),
                        ToastTone::Success,
                    );
                }
                if same_panel && let Some(panel) = self.git_panel.as_mut() {
                    panel.error = None;
                    if matches!(op.pending, GitPanelPending::Committing) {
                        panel
                            .message
                            .update(cx, |input, cx| input.set_content("", cx));
                    }
                }
                // A "Sync branch…" pull is half the sync — chain the push so
                // commits the upstream lacks get published too. The push
                // inherits the picker's spinner and settles it when it lands.
                let sync_push = op.sync_branch
                    && matches!(
                        result,
                        WorkspaceResult::Pull {
                            outcome: PullOutcome::Clean | PullOutcome::UpToDate { .. },
                        }
                    );
                if sync_push {
                    self.start_sync_branch_push(
                        op.workspace.clone(),
                        op.sync_branch_name.clone(),
                        op.toast_id,
                        cx,
                    );
                } else if let Some(branch) = &op.sync_branch_name {
                    let (message, tone) = match result {
                        WorkspaceResult::Pull {
                            outcome: PullOutcome::UpToDate { upstream },
                        } => (
                            tr!(
                                "sync_branch.up_to_date",
                                branch = branch.clone(),
                                upstream = upstream
                            ),
                            ToastTone::Notice,
                        ),
                        _ => (
                            tr!("sync_branch.synced", branch = branch.clone()),
                            ToastTone::Success,
                        ),
                    };
                    self.settle_operation_toast(op.toast_id, message, tone);
                }
                self.invalidate_workspace_queries(cx);
                self.refresh_git_panel(cx);
                self.refresh_git_panel_commits(cx);
            }
            Err(error) => {
                if matches!(
                    op.pending,
                    GitPanelPending::PushingBase | GitPanelPending::SyncingBase
                ) || op
                    .archive_follow_up
                    .and_then(push_base::ArchiveFollowUp::requested)
                    .is_some()
                {
                    // Transcript pushes have no panel to carry an error —
                    // the failure modal is their surface, whatever went
                    // wrong.
                    self.dismiss_operation_toast(op.toast_id);
                    let kind = match op.pending {
                        GitPanelPending::SyncingBase => push_base::PushBaseFailureKind::Sync,
                        GitPanelPending::Pushing => push_base::PushBaseFailureKind::Workspace,
                        _ => push_base::PushBaseFailureKind::Push,
                    };
                    let archive_task = if op.pending == GitPanelPending::SyncingBase {
                        self.push_base_retry.take().and_then(|(_, _, task)| task)
                    } else {
                        op.archive_follow_up
                            .and_then(push_base::ArchiveFollowUp::requested)
                    };
                    self.open_push_base_failure(
                        op.workspace.clone(),
                        op.base.clone().unwrap_or_default(),
                        None,
                        error.to_string(),
                        kind,
                        archive_task,
                        cx,
                    );
                } else {
                    // Transcript-owned lands already carry their error. Other
                    // operations still need a toast when the panel is closed,
                    // or when they originally reported progress through one.
                    if same_panel && let Some(panel) = self.git_panel.as_mut() {
                        panel.error = Some(error.to_string());
                    }
                    if op.transcript_session.is_none()
                        && (op.toast_id.is_some() || !same_panel || op.sync_branch)
                    {
                        self.settle_operation_toast(
                            op.toast_id,
                            error.to_string(),
                            ToastTone::Alert,
                        );
                    }
                }
                self.invalidate_workspace_queries(cx);
                cx.notify();
            }
        }
        // A landed operation may have moved the counts the "Sync branch…"
        // project step is showing — re-probe while its list is up.
        if self.sync_branch_projects_open() {
            self.fetch_sync_branch_project_divergence(cx);
        }
    }

    /// Record `base` as the base branch of every session rooted at
    /// `workspace`. A completed base-change rebase — or a conflicted one
    /// handed to a chat to finish — makes it the branch `Land` targets from
    /// here on. Sessions sharing the worktree move together.
    fn set_workspace_base_branch(&mut self, workspace: &Path, base: &str, cx: &mut Context<Self>) {
        let session_ids: Vec<Uuid> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                matches!(&session.workspace, SessionWorkspace::Worktree { .. })
                    && self.workspace_path_for_session(session) == Some(workspace)
            })
            .map(|session| session.id)
            .collect();
        let mut changed = false;
        for session_id in session_ids {
            if let Some(session) = self.state.session_mut(session_id)
                && let SessionWorkspace::Worktree { base_branch, .. } = &mut session.workspace
                && base_branch.as_deref() != Some(base)
            {
                *base_branch = Some(base.to_owned());
                changed = true;
            }
        }
        if changed {
            self.save();
        }
        cx.notify();
    }

    /// Records that every session rooted at `workspace` landed its work on
    /// the base — the flag a session row shows as landed once archived. A
    /// worktree path identifies one session; a local checkout is shared by
    /// the project's sessions, which all saw their tree land together.
    fn mark_workspace_sessions_landed(
        &mut self,
        workspace: &Path,
        persisted_by_daemon: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let session_ids: Vec<Uuid> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                session.landed_at.is_none()
                    && self.workspace_path_for_session(session) == Some(workspace)
            })
            .map(|session| session.id)
            .collect();
        if session_ids.is_empty() {
            return false;
        }
        let now = unix_time();
        for session_id in session_ids {
            if let Some(session) = self.state.sessions.iter_mut().find(|s| s.id == session_id) {
                session.landed_at = Some(now);
            }
            if !persisted_by_daemon {
                self.state.mark_session_dirty(session_id);
            }
        }
        cx.notify();
        !persisted_by_daemon
    }

    /// A "Landed on `base`" row in the transcript of every session rooted at
    /// `workspace` — the same set `mark_workspace_sessions_landed` flags,
    /// except the row is written per land rather than once: a repeat land
    /// after new commits appends another. The message keeps `content` as the
    /// pill fallback and `turn_id` unset so a rewind never drops it.
    /// `exclude_session` already has its operation's progress row updated.
    fn record_landed_transcript_notice(
        &mut self,
        workspace: &Path,
        base: &str,
        commits: Vec<CommitEntry>,
        ahead: u64,
        exclude_session: Option<Uuid>,
    ) -> bool {
        let notice = TranscriptNotice::Landed {
            base: base.to_owned(),
            commits,
            ahead,
        };
        let content = tr!("transcript.landed", base = base);
        let mut save = false;
        for session in self
            .state
            .sessions
            .iter()
            .filter(|session| {
                Some(session.id) != exclude_session
                    && self.workspace_path_for_session(session) == Some(workspace)
            })
            .map(|session| session.id)
            .collect::<Vec<_>>()
        {
            let mut message = Message::new(MessageRole::System, content.clone());
            message.notice = Some(notice.clone());
            save |= self.append_landing_receipt(session, message);
        }
        save
    }

    /// Settle an operation's spinner toast to its result: resolve it in
    /// place while it is still the visible toast, or raise a fresh toast
    /// when something else took the slot. Operations that never raised one
    /// get the fresh toast unconditionally.
    pub(super) fn settle_operation_toast(
        &mut self,
        toast_id: Option<u64>,
        message: impl Into<String>,
        tone: ToastTone,
    ) {
        if toast_id.is_some_and(|id| self.toast.as_ref().is_some_and(|toast| toast.id == id)) {
            self.update_toast(message, tone);
        } else {
            self.show_toast_with_tone(message, tone, None);
        }
    }

    /// Retire an operation's spinner toast with no result to show — a
    /// conflict modal took over. Only fires while that toast is still the
    /// visible one.
    pub(super) fn dismiss_operation_toast(&mut self, toast_id: Option<u64>) {
        if toast_id.is_some_and(|id| self.toast.as_ref().is_some_and(|toast| toast.id == id)) {
            self.hide_toast();
        }
    }

    fn stage_git_panel_file(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if staged {
                        client.request(WorkspaceOperation::UnstageFile {
                            cwd: workspace,
                            path,
                        })
                    } else {
                        client.request(WorkspaceOperation::StageFile {
                            cwd: workspace,
                            path,
                        })
                    }
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                if let Err(error) = result {
                    panel.error = Some(error.to_string());
                }
                // Any inspect already in flight read the pre-stage index —
                // bump the generation so its landing is discarded, then
                // re-read.
                waku.git_panel_generation = waku.git_panel_generation.wrapping_add(1);
                panel.snapshot_loading = false;
                waku.invalidate_workspace_queries(cx);
                waku.refresh_git_panel(cx);
            });
        })
        .detach();
    }

    /// `git restore` a tracked path back to HEAD — or delete an untracked
    /// one — after the discard modal confirms. Same post-op shape as
    /// staging: bump the generation so a stale inspect cannot land over the
    /// re-read.
    fn discard_git_panel_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::DiscardFile {
                        cwd: workspace,
                        path,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                if let Err(error) = result {
                    panel.error = Some(error.to_string());
                }
                waku.git_panel_generation = waku.git_panel_generation.wrapping_add(1);
                panel.snapshot_loading = false;
                waku.invalidate_workspace_queries(cx);
                waku.refresh_git_panel(cx);
            });
        })
        .detach();
    }

    /// Append the row's path to the repository's `.gitignore`, then re-read
    /// the panel — the file drops out of the changes list.
    fn ignore_git_panel_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        let panel_id = panel.id;
        let workspace = panel.workspace.clone();
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::IgnoreFile {
                        cwd: workspace,
                        path,
                    })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some(panel) = waku.git_panel.as_mut() else {
                    return;
                };
                if panel.id != panel_id {
                    return;
                }
                if let Err(error) = result {
                    panel.error = Some(error.to_string());
                }
                waku.git_panel_generation = waku.git_panel_generation.wrapping_add(1);
                panel.snapshot_loading = false;
                waku.invalidate_workspace_queries(cx);
                waku.refresh_git_panel(cx);
            });
        })
        .detach();
    }

    /// Track the pointer over a changed-file row; a dwell opens the diff
    /// preview, and once open gliding to a sibling retargets it immediately.
    fn git_panel_file_row_hovered(
        &mut self,
        path: String,
        staged: bool,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            let leaving = self
                .git_panel_hover
                .as_ref()
                .is_some_and(|hover| hover.targets(&path, staged) && hover.row_hovered);
            if !leaving {
                return;
            }
            if let Some(hover) = self.git_panel_hover.as_mut() {
                hover.row_hovered = false;
            }
            self.schedule_git_panel_hover_close(cx);
            return;
        }

        self.git_panel_hover_generation = self.git_panel_hover_generation.wrapping_add(1);
        let generation = self.git_panel_hover_generation;
        let mut retarget = false;
        match self.git_panel_hover.as_mut() {
            Some(hover) if hover.open => {
                if !hover.targets(&path, staged) {
                    hover.path = path.clone();
                    hover.staged = staged;
                    hover.scroll_handle = ScrollHandle::new();
                    retarget = true;
                }
                hover.row_hovered = true;
                hover.card_hovered = false;
            }
            _ => {
                self.git_panel_hover = Some(GitPanelDiffHover {
                    path: path.clone(),
                    staged,
                    row_hovered: true,
                    card_hovered: false,
                    open: false,
                    scroll_handle: ScrollHandle::new(),
                    scrollbar: ScrollbarState::new(),
                });
                retarget = true;
            }
        }
        if retarget {
            self.ensure_git_panel_file_diff(&path, staged, cx);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(GIT_PANEL_HOVER_OPEN_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git_panel_hover_generation != generation {
                    return;
                }
                let Some(hover) = this.git_panel_hover.as_mut() else {
                    return;
                };
                if !hover.row_hovered || hover.open {
                    return;
                }
                hover.open = true;
                let (path, staged) = (hover.path.clone(), hover.staged);
                this.ensure_git_panel_file_diff(&path, staged, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn git_panel_file_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let Some(hover) = self.git_panel_hover.as_mut() else {
            return;
        };
        if hover.card_hovered == hovered {
            return;
        }
        hover.card_hovered = hovered;
        self.git_panel_hover_generation = self.git_panel_hover_generation.wrapping_add(1);
        if !hovered {
            self.schedule_git_panel_hover_close(cx);
        }
    }

    fn schedule_git_panel_hover_close(&mut self, cx: &mut Context<Self>) {
        self.git_panel_hover_generation = self.git_panel_hover_generation.wrapping_add(1);
        let generation = self.git_panel_hover_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(GIT_PANEL_HOVER_CLOSE_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git_panel_hover_generation != generation {
                    return;
                }
                let close = this
                    .git_panel_hover
                    .as_ref()
                    .is_some_and(|hover| !hover.row_hovered && !hover.card_hovered);
                if close {
                    this.git_panel_hover = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn git_panel_commit_row_hovered(
        &mut self,
        sha: String,
        history_index: Option<usize>,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(hover) = self
            .git_panel_commit_hover
            .as_mut()
            .filter(|hover| hover.sha == sha)
        {
            hover.row_hovered = hovered;
        } else if hovered {
            let previous = self.git_panel_commit_hover.take();
            let open = previous
                .as_ref()
                .filter(|hover| hover.open)
                .and_then(|hover| hover.history_index)
                .zip(history_index)
                .is_some_and(|(old, new)| {
                    PREVIEW_OFFSETS
                        .iter()
                        .any(|&offset| old.checked_add_signed(offset) == Some(new))
                });
            self.git_panel_commit_hover = Some(GitPanelCommitHover {
                sha,
                history_index,
                pending: VecDeque::new(),
                loading: previous.and_then(|hover| hover.loading),
                row_hovered: true,
                card_hovered: false,
                open,
            });
            if open {
                self.prefetch_git_commit_previews(cx);
            }
            cx.notify();
        } else {
            return;
        }
        self.update_git_commit_hover(cx);
    }

    // Allow the pointer to cross between the row and its deferred card in either order.
    fn update_git_commit_hover(&mut self, cx: &mut Context<Self>) {
        self.git_panel_commit_hover_generation =
            self.git_panel_commit_hover_generation.wrapping_add(1);
        let generation = self.git_panel_commit_hover_generation;
        let Some(hover) = &self.git_panel_commit_hover else {
            return;
        };
        let show = hover.row_hovered || hover.card_hovered;
        if !show && !hover.open {
            self.git_panel_commit_hover = None;
            return;
        }
        if show == hover.open {
            return;
        }
        let delay = if show {
            GIT_PANEL_HOVER_OPEN_DELAY
        } else {
            GIT_PANEL_HOVER_CLOSE_DELAY
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.git_panel_commit_hover_generation != generation {
                    return;
                }
                if show {
                    if let Some(hover) = this.git_panel_commit_hover.as_mut() {
                        hover.open = true;
                        this.prefetch_git_commit_previews(cx);
                    }
                } else {
                    this.git_panel_commit_hover = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prefetch_git_commit_previews(&mut self, cx: &mut Context<Self>) {
        let (Some(panel), Some(hover)) = (&self.git_panel, &mut self.git_panel_commit_hover) else {
            return;
        };
        // Search and upstream rows already include their counts.
        let Some(index) = hover.history_index else {
            return;
        };
        if panel
            .commits
            .get(index)
            .is_none_or(|entry| entry.sha != hover.sha)
        {
            return;
        }
        // Moving the pointer replaces queued work. Only the current lookup
        // may finish outside the new window, even during a fast sweep.
        hover.pending = PREVIEW_OFFSETS
            .iter()
            .filter_map(|&offset| panel.commits.get(index.checked_add_signed(offset)?))
            .filter(|entry| {
                !panel.commit_previews.contains_key(&entry.sha)
                    && hover.loading.as_ref() != Some(&entry.sha)
            })
            .map(|entry| entry.sha.clone())
            .collect();
        self.load_next_git_commit_preview(cx);
    }

    fn load_next_git_commit_preview(&mut self, cx: &mut Context<Self>) {
        let (Some(panel), Some(hover)) = (&self.git_panel, &mut self.git_panel_commit_hover) else {
            return;
        };
        if !hover.open || hover.loading.is_some() {
            return;
        }
        let Some(sha) = hover.pending.pop_front() else {
            return;
        };
        let panel_id = panel.id;
        let cwd = panel.workspace.clone();
        hover.loading = Some(sha.clone());
        let Some(client) = self.workspace_client_for_path(&cwd) else {
            if let Some(hover) = &mut self.git_panel_commit_hover {
                hover.loading = None;
            }
            return;
        };
        cx.spawn(async move |this, cx| {
            let request_sha = sha.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(WorkspaceOperation::CommitEntry {
                        cwd,
                        sha: request_sha,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this.git_panel.as_mut().filter(|panel| panel.id == panel_id)
                else {
                    return;
                };
                if let Ok(WorkspaceResult::CommitEntry { entry }) = result {
                    panel.commit_previews.insert(entry.sha.clone(), entry);
                    if this
                        .git_panel_commit_hover
                        .as_ref()
                        .is_some_and(|hover| hover.open && hover.sha == sha)
                    {
                        cx.notify();
                    }
                }
                if let Some(hover) = &mut this.git_panel_commit_hover
                    && hover.loading.as_ref() == Some(&sha)
                {
                    hover.loading = None;
                    this.load_next_git_commit_preview(cx);
                }
            });
        })
        .detach();
    }

    /// Open the selected commit in the main area.
    fn open_git_panel_commit_diff(
        &mut self,
        entry: &CommitEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git_panel_commit_hover = None;
        // Re-clicking the open commit collapses the expanded view.
        if self
            .git_panel_commit_diff
            .as_ref()
            .is_some_and(|modal| modal.sha == entry.sha)
        {
            self.git_panel_commit_diff = None;
            cx.notify();
            return;
        }
        let Some(panel) = self.git_panel.as_ref() else {
            return;
        };
        self.open_commit_diff(panel.workspace.clone(), entry, cx);
        window.focus(&self.git_commit_overview_focus(cx), cx);
    }

    fn navigate_git_commit(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(panel), Some(diff)) =
            (self.git_panel.as_mut(), self.git_panel_commit_diff.as_ref())
        else {
            return;
        };
        if panel.workspace != diff.workspace {
            return;
        }
        let search = &mut panel.commit_search;
        let upstream = if !search.active()
            && panel.upstream_expanded
            && panel
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.upstream.is_some())
        {
            panel.upstream_commits.as_slice()
        } else {
            &[]
        };
        let history = if search.active() {
            &search.entries
        } else {
            &panel.commits
        };
        let mut entries = upstream.iter().chain(history);
        let Some(index) = entries
            .clone()
            .position(|entry| entry.sha == diff.sha)
            .and_then(|index| index.checked_add_signed(delta))
        else {
            return;
        };
        let Some(entry) = entries.nth(index).cloned() else {
            if search.active() && search.next_offset.is_some() {
                self.fetch_git_commit_search(Duration::ZERO, cx);
            }
            return;
        };
        if search.active() {
            search.selected = index;
            search.scroll.scroll_to_item(index);
        } else {
            // The history viewport has one child containing the entire graph.
            let scroll = &panel.commits_scroll;
            let header = if panel
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.upstream.is_some())
            {
                24.0
            } else {
                0.0
            };
            let offset = scroll.offset();
            let top = px(4.0 + header + index as f32 * GIT_PANEL_COMMIT_ROW_HEIGHT) + offset.y;
            if let Some(y) = file_search::revealed_scroll_offset(
                offset.y,
                scroll.max_offset().y,
                top,
                px(GIT_PANEL_COMMIT_ROW_HEIGHT),
                px(0.0),
                scroll.bounds().size.height,
            ) {
                scroll.set_offset(point(offset.x, y));
            }
        }
        self.open_git_panel_commit_diff(&entry, window, cx);
    }

    /// Shared by Git panel rows and transcript SHAs.
    fn open_commit_diff(
        &mut self,
        workspace: PathBuf,
        entry: &CommitEntry,
        cx: &mut Context<Self>,
    ) {
        self.git_panel_commit_hover = None;
        self.transcript_commit_hover = None;
        *self.transcript_selection.hovered_commit.borrow_mut() = None;
        let sha = entry.sha.clone();
        let request_id = Uuid::new_v4();
        let owner = self.right_panel_live_owner;
        self.git_panel_commit_diff = Some(GitPanelCommitDiff {
            request_id,
            requested_sha: sha.clone(),
            sha: sha.clone(),
            workspace: workspace.clone(),
            subject: entry.subject.clone(),
            body: entry.body.clone(),
            state: GitPanelCommitDiffState::Loading,
            list_state: ListState::new(0, ListAlignment::Top, px(GIT_PANEL_MODAL_HEIGHT)),
            visible_line_indexes: Vec::new(),
            collapsed_files: HashSet::new(),
            scrollbar: ScrollbarState::new(),
            body_scroll: ScrollHandle::new(),
            body_scrollbar: ScrollbarState::new(),
            expanded_paths: HashSet::new(),
            selected_file: None,
            tree_scroll: ScrollHandle::new(),
            tree_scrollbar: ScrollbarState::new(),
        });
        let Some(client) = self.workspace_client_for_path(&workspace) else {
            if let Some(diff) = self.git_panel_commit_diff.as_mut() {
                diff.state = GitPanelCommitDiffState::Failed(tr!("errors.daemon_disconnected"));
            }
            cx.notify();
            return;
        };
        cx.notify();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .request(WorkspaceOperation::CommitDiff {
                            cwd: workspace.clone(),
                            sha,
                        })
                        .map(|result| match result {
                            WorkspaceResult::ReviewDiff { data } => {
                                let attrs = crate::gitattributes::load_for_paths(
                                    &client,
                                    &workspace,
                                    crate::gitattributes::numstat_paths(&data.numstat),
                                );
                                crate::review_diff::parse_collected(
                                    ReviewDiffSource::Commit,
                                    &data.numstat,
                                    &data.patch,
                                    data.complete_context,
                                    attrs.as_ref(),
                                )
                            }
                            _ => crate::review_diff::parse_collected(
                                ReviewDiffSource::Commit,
                                "",
                                "",
                                true,
                                None,
                            ),
                        })
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let live = waku.right_panel_live_owner == owner;
                let overview = if live {
                    waku.git_panel_commit_diff.as_mut()
                } else {
                    waku.right_panel_states
                        .get_mut(&owner)
                        .and_then(|panel| panel.git_panel_commit_diff.as_mut())
                };
                let Some(modal) = overview.filter(|overview| overview.request_id == request_id)
                else {
                    return;
                };
                match result {
                    Ok(snapshot) => {
                        let count = snapshot.lines.len();
                        modal.visible_line_indexes = (0..count).collect();
                        modal.collapsed_files.clear();
                        modal.expanded_paths = snapshot
                            .files
                            .iter()
                            .flat_map(|file| {
                                file.path
                                    .match_indices('/')
                                    .map(|(index, _)| file.path[..index].to_owned())
                                    .collect::<Vec<_>>()
                            })
                            .collect();
                        modal.selected_file = (!snapshot.files.is_empty()).then_some(0);
                        modal.state = GitPanelCommitDiffState::Ready(Arc::new(snapshot));
                        modal.list_state.reset(count);
                    }
                    Err(error) => {
                        modal.state = GitPanelCommitDiffState::Failed(error.to_string());
                    }
                }
                if live {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Record `sha` as a confirmed commit: its transcript ranges gain the
    /// underline, hit-testing, and hover popover from the next paint on.
    fn mark_transcript_commit_resolved(&self, sha: &str) {
        self.transcript_selection
            .resolved_commits
            .borrow_mut()
            .insert(sha.to_owned());
    }

    /// The commit entry already known for `sha`, either from the Git panel's
    /// loaded history or a transcript lookup that has landed.
    fn transcript_commit_entry(&self, sha: &str) -> Option<CommitEntry> {
        if let Some(TranscriptCommitDetail::Ready(entry, _)) =
            self.transcript_commit_details.get(sha)
        {
            return Some(entry.clone());
        }
        if crate::model::ReferenceContext::decode_reference(sha).is_some() {
            return None;
        }
        self.git_panel.as_ref().and_then(|panel| {
            panel
                .commits
                .iter()
                .find(|entry| commit_entry_matches(entry, sha))
                .cloned()
        })
    }

    /// The commit-specific actions a right-clicked transcript SHA contributes
    /// before the message's usual context-menu items.
    pub(super) fn transcript_commit_menu_items(
        &self,
        sha: &str,
        cx: &mut Context<Self>,
    ) -> Vec<MenuItem> {
        let entry = self.transcript_commit_entry(sha);
        let full_sha = entry
            .as_ref()
            .map_or_else(|| reference_sha(sha).to_owned(), |entry| entry.sha.clone());
        let message = entry.as_ref().map(|entry| {
            let body = entry.body.trim();
            if body.is_empty() {
                entry.subject.clone()
            } else {
                format!("{}\n\n{body}", entry.subject)
            }
        });
        let open_sha = if crate::model::ReferenceContext::decode_reference(sha).is_some() {
            sha.to_owned()
        } else {
            full_sha.clone()
        };
        let waku = cx.entity().downgrade();
        let mut items = vec![MenuItem::new(
            tr!("git_panel.copy_commit_hash"),
            move |_, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(full_sha.clone()));
            },
        )];
        if let Some(message) = message {
            items.push(MenuItem::new(
                tr!("git_panel.copy_commit_message"),
                move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(message.clone()));
                },
            ));
        }
        items.push(
            MenuItem::new(tr!("git_panel.open_commit_diff"), move |window, cx| {
                let _ = waku.update(cx, |this, cx| {
                    this.open_transcript_commit_diff_for_sha(&open_sha, window, cx);
                });
            })
            // The Review-tab route serves owners the Git panel cannot host.
            .disabled(!self.state.git_panel_enabled && self.git_panel_owner_allowed()),
        );
        items
    }

    /// Fetch a transcript SHA's metadata once. The request goes through the
    /// daemon so render and hit-testing never touch Git or the filesystem.
    /// Infrastructure gaps — no workspace, no daemon connection — leave the
    /// candidate unrecorded so a later pass retries; only a definitive answer
    /// lands in `transcript_commit_details`, where `Failed` means "not a
    /// commit" rather than "couldn't ask".
    pub(super) fn ensure_transcript_commit_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        if self.transcript_commit_details.contains_key(sha) {
            return;
        }
        let reference = crate::model::ReferenceContext::decode_reference(sha);
        if reference.is_none()
            && self.big_picture.rush_session_id().is_none()
            && let Some(entry) = self.git_panel.as_ref().and_then(|panel| {
                panel
                    .commit_previews
                    .values()
                    .find(|entry| commit_entry_matches(entry, sha))
                    .cloned()
            })
        {
            self.transcript_commit_details.insert(
                sha.to_owned(),
                TranscriptCommitDetail::Ready(
                    entry,
                    self.transcript_workspace_path()
                        .unwrap_or(std::path::Path::new(""))
                        .to_path_buf(),
                ),
            );
            self.mark_transcript_commit_resolved(sha);
            return;
        }
        let Some(workspace) = reference
            .as_ref()
            .map(|(context, _)| context.workspace().to_path_buf())
            .or_else(|| {
                self.transcript_workspace_path()
                    .map(std::path::Path::to_path_buf)
            })
        else {
            return;
        };
        let session_id = self.transcript_session_id();
        let key = sha.to_owned();
        let requested_sha = sha.to_owned();
        let request_sha = reference_sha(sha).to_owned();
        let daemon = reference
            .as_ref()
            .and_then(|_| self.transcript_boss_chat_key());
        let client = match daemon {
            Some(key) => self
                .daemons
                .supervisor(key)
                .map(|daemon| waku_client::WorkspaceClient::new(daemon.client())),
            None => self.workspace_client_for_path(&workspace),
        };
        let Some(client) = client else {
            return;
        };
        self.transcript_commit_details
            .insert(key.clone(), TranscriptCommitDetail::Loading);
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let workspace = if let Some((context, _)) = reference {
                        match client
                            .request(WorkspaceOperation::ResolveReferenceWorkspace { context })?
                        {
                            WorkspaceResult::ReferenceWorkspace { path } => path,
                            _ => anyhow::bail!("unexpected workspace result"),
                        }
                    } else {
                        workspace
                    };
                    let result = client.request(WorkspaceOperation::CommitEntry {
                        cwd: workspace.clone(),
                        sha: request_sha,
                    })?;
                    Ok::<_, anyhow::Error>((result, workspace))
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                if waku.transcript_session_id() != session_id {
                    return;
                }
                let detail = match result {
                    Ok((WorkspaceResult::CommitEntry { entry }, workspace)) => {
                        // A transcript-clicked SHA may have opened the modal
                        // with only the written abbreviation for a title. Land
                        // its metadata there too.
                        if let Some(modal) = waku.git_panel_commit_diff.as_mut()
                            && (modal.requested_sha == requested_sha || modal.sha == entry.sha)
                        {
                            modal.sha = entry.sha.clone();
                            modal.subject = entry.subject.clone();
                            modal.body = entry.body.clone();
                        }
                        TranscriptCommitDetail::Ready(entry, workspace)
                    }
                    Ok(_) => TranscriptCommitDetail::Failed(SharedString::from(
                        "unexpected workspace result",
                    )),
                    Err(error) => {
                        TranscriptCommitDetail::Failed(SharedString::from(error.to_string()))
                    }
                };
                if matches!(detail, TranscriptCommitDetail::Ready(_, _)) {
                    waku.mark_transcript_commit_resolved(&key);
                }
                waku.transcript_commit_details.insert(key, detail);
                cx.notify();
            });
        })
        .detach();
    }

    /// Resolve every commit candidate the transcript currently paints — one
    /// daemon request per unique SHA, deduplicated by
    /// `transcript_commit_details`. Runs from `render_transcript` so a
    /// candidate is verified as soon as it scrolls on screen; until a `Ready`
    /// entry lands the range stays plain text, which is what keeps
    /// hex-looking ids (UUID segments, content hashes) non-interactive.
    pub(super) fn resolve_transcript_commit_refs(&mut self, cx: &mut Context<Self>) {
        let candidates: Vec<String> = {
            let registry = self.transcript_selection.registry.borrow();
            registry
                .entries()
                .iter()
                .flat_map(|entry| entry.commit_refs.iter())
                .filter(|(_, sha)| !self.transcript_commit_details.contains_key(sha.as_str()))
                .map(|(_, sha)| sha.clone())
                .collect()
        };
        for sha in candidates {
            self.ensure_transcript_commit_detail(&sha, cx);
        }
    }

    /// A transcript SHA's hover: fetch its metadata immediately, then reveal
    /// the card after the same dwell the commit rows use.
    pub(super) fn transcript_commit_hover_changed(
        &mut self,
        hit: Option<TranscriptCommitHit>,
        cx: &mut Context<Self>,
    ) {
        self.transcript_commit_hover = hit.map(|hit| TranscriptCommitHover {
            key: hit.key,
            range: hit.range,
            sha: hit.sha,
            open: false,
        });
        if let Some(hover) = &self.transcript_commit_hover {
            let key = hover.key.clone();
            let range = hover.range.clone();
            let sha = hover.sha.clone();
            self.ensure_transcript_commit_detail(&sha, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(GIT_PANEL_HOVER_OPEN_DELAY)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.transcript_commit_hover.as_ref().is_some_and(|hover| {
                        !hover.open && hover.key == key && hover.range == range && hover.sha == sha
                    }) && let Some(hover) = this.transcript_commit_hover.as_mut()
                    {
                        hover.open = true;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// A transcript SHA's click: reveal the Git panel and open the commit in
    /// it, using the fetched entry when it is already known and patching its
    /// title when the lookup lands otherwise.
    pub(super) fn open_transcript_commit_diff(
        &mut self,
        hit: TranscriptCommitHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_transcript_commit_diff_for_sha(&hit.sha, window, cx);
    }

    /// Open the same diff as a transcript click from a context-menu action.
    pub(super) fn transcript_commit_uses_review(&self) -> bool {
        self.boss_git_panel_key().is_some() || !self.git_panel_owner_allowed()
    }

    pub(super) fn open_transcript_commit_diff_for_sha(
        &mut self,
        sha: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.big_picture.rush_session_id().is_some() {
            if let Some(TranscriptCommitDetail::Ready(entry, workspace)) =
                self.transcript_commit_details.get(sha)
            {
                self.open_commit_diff(workspace.clone(), &entry.clone(), cx);
            }
            return;
        }
        // Boss Chat references can point to a repository other than the
        // Git tab's selected project, so open them in Review.
        let review_tab = self.transcript_commit_uses_review();
        if !self.state.git_panel_enabled && !review_tab {
            return;
        }
        if !review_tab {
            self.set_git_panel_visible(true, window, cx);
        }
        let Some(workspace) = self
            .transcript_commit_details
            .get(sha)
            .and_then(|detail| match detail {
                TranscriptCommitDetail::Ready(_, workspace) => Some(workspace.clone()),
                _ => None,
            })
            .or_else(|| {
                self.selected_workspace_path()
                    .map(std::path::Path::to_path_buf)
            })
        else {
            return;
        };
        let entry = self.transcript_commit_entry(sha).unwrap_or_else(|| {
            self.ensure_transcript_commit_detail(sha, cx);
            CommitEntry {
                short_sha: reference_sha(sha).chars().take(7).collect(),
                sha: reference_sha(sha).to_owned(),
                subject: reference_sha(sha).to_owned(),
                body: String::new(),
                author: String::new(),
                author_email: String::new(),
                authored_at: 0,
                additions: 0,
                deletions: 0,
            }
        });
        if let Some((context, _)) = crate::model::ReferenceContext::decode_reference(sha) {
            let daemon = self.transcript_boss_chat_key();
            let client = match daemon {
                Some(key) => self
                    .daemons
                    .supervisor(key)
                    .map(|daemon| waku_client::WorkspaceClient::new(daemon.client())),
                None => self.workspace_client_for_path(context.workspace()),
            };
            let Some(client) = client else {
                return;
            };
            let session_id = self.transcript_session_id();
            let request_sha = entry.sha.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let workspace = match client
                            .request(WorkspaceOperation::ResolveReferenceWorkspace { context })?
                        {
                            WorkspaceResult::ReferenceWorkspace { path } => path,
                            _ => anyhow::bail!("unexpected workspace result"),
                        };
                        let entry = match client.request(WorkspaceOperation::CommitEntry {
                            cwd: workspace.clone(),
                            sha: request_sha,
                        })? {
                            WorkspaceResult::CommitEntry { entry } => entry,
                            _ => anyhow::bail!("unexpected workspace result"),
                        };
                        Ok::<_, anyhow::Error>((workspace, entry))
                    })
                    .await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok((path, entry)) => {
                        if this.transcript_session_id() == session_id {
                            if review_tab {
                                this.open_right_panel_commit_review_on(path, &entry.sha, daemon, cx);
                            } else {
                                this.open_commit_diff(path, &entry, cx);
                            }
                        }
                    }
                    Err(error) => {
                        this.show_toast(error.to_string());
                        cx.notify();
                    }
                });
            })
            .detach();
        } else if review_tab {
            self.open_right_panel_commit_review(workspace, &entry.sha, cx);
        } else {
            self.open_commit_diff(workspace, &entry, cx);
        }
    }

    /// The transcript SHA's commit view where the Git panel cannot host it —
    /// boss surfaces — pinned to the right panel's Review tab. A new target
    /// drops the loaded snapshot the way a source switch does; the refresh
    /// `open_right_panel_surface` runs refetches through `CommitDiff`.
    pub(super) fn open_right_panel_commit_review(
        &mut self,
        workspace: PathBuf,
        sha: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_right_panel_commit_review_on(workspace, sha, None, cx);
    }

    pub(super) fn open_right_panel_commit_review_on(
        &mut self,
        workspace: PathBuf,
        sha: &str,
        daemon: Option<waku_client::DaemonKey>,
        cx: &mut Context<Self>,
    ) {
        if self.qa_window.is_some() {
            return;
        }
        self.transcript_commit_hover = None;
        *self.transcript_selection.hovered_commit.borrow_mut() = None;
        let retargeted = self.right_panel_diff_commit.as_ref().is_none_or(|commit| {
            commit.sha != sha || commit.workspace != workspace || commit.daemon != daemon
        });
        self.right_panel_diff_commit = Some(RightPanelDiffCommit {
            sha: sha.to_owned(),
            workspace,
            daemon,
        });
        if retargeted {
            self.right_panel_diff_selection.clear();
            self.right_panel_diff_snapshot = None;
            self.right_panel_diff_error = None;
            self.right_panel_diff_selected_file = None;
            self.right_panel_diff_expanded_paths.clear();
            self.right_panel_diff_tree_cursor = None;
            self.right_panel_diff_tree_rows.borrow_mut().clear();
            self.right_panel_diff_tree_list_state.reset(0);
            self.right_panel_diff_list_state.reset(0);
        }
        self.set_right_panel_diff_source(ReviewDiffSource::Commit, cx);
    }

    /// First on-screen glyph rect of a transcript SHA, for anchoring its card.
    fn transcript_commit_anchor(
        &self,
        key: &crate::md::selection::TextKey,
        range: &Range<usize>,
    ) -> Option<Bounds<Pixels>> {
        let registry = self.transcript_selection.registry.borrow();
        let entry = registry.entries().iter().find(|entry| entry.key == *key)?;
        if entry.geometry.is_missing() {
            return None;
        }
        let viewport = self.active_transcript_rows().viewport_bounds();
        crate::md::render::text_range_bounds(&entry.geometry, range)
            .into_iter()
            .find(|rect| rect.bottom() > viewport.top() && rect.top() < viewport.bottom())
    }

    /// The transcript SHA popover — the same commit card as the panel row,
    /// anchored to the underlined text. Loading and failure retain the card's
    /// chrome so a slow lookup still acknowledges the hover.
    pub(super) fn render_transcript_commit_popover(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hover = self
            .transcript_commit_hover
            .as_ref()
            .filter(|hover| hover.open)?;
        let anchor = self.transcript_commit_anchor(&hover.key, &hover.range)?;
        let theme = Theme::current(cx);
        let detail = self.transcript_commit_details.get(&hover.sha);
        let card = match detail {
            Some(TranscriptCommitDetail::Ready(entry, _)) => {
                git_panel_commit_card(entry, &theme, None)
            }
            Some(TranscriptCommitDetail::Failed(error)) => div()
                .overflow_hidden()
                .rounded(px(10.0))
                .border(hairline())
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_lg()
                .px(px(12.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .font_family(crate::fonts::current(cx).code)
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(reference_sha(&hover.sha).to_owned()),
                )
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(theme.danger)
                        .child(error.clone()),
                )
                .into_any_element(),
            _ => div()
                .overflow_hidden()
                .rounded(px(10.0))
                .border(hairline())
                .border_color(theme.border)
                .bg(theme.raised)
                .shadow_lg()
                .px(px(12.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    12.0,
                    theme.text_tertiary,
                )))
                .child(
                    div()
                        .font_family(crate::fonts::current(cx).code)
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(reference_sha(&hover.sha).to_owned()),
                )
                .into_any_element(),
        };
        Some(
            deferred(FloatingSurface::new(
                div()
                    .id("transcript-commit-popover")
                    .w(px(360.0))
                    .child(card)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .into_any_element(),
                anchor,
                MenuAlign::AboveLeft,
                px(6.0),
                px(8.0),
            ))
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// The app a commit file opens in: the persisted "open in" choice while
    /// it is an editor, otherwise the first installed editor — the catalog
    /// also lists the file manager and terminals, which cannot take a file.
    /// A deliberate non-editor pick is still honored last.
    pub(super) fn preferred_file_app(&self) -> Option<&crate::platform::ExternalApp> {
        let persisted = self
            .state
            .open_in_app
            .as_deref()
            .and_then(|id| self.open_in_apps.iter().find(|app| app.id == id));
        persisted
            .filter(|app| app.is_editor())
            .or_else(|| self.open_in_apps.iter().find(|app| app.is_editor()))
            .or(persisted)
    }

    /// A file's "open" affordance in the commit modal — `None` opens the
    /// file, `Some` lands the editor on that line when the app takes a line
    /// deep link.
    fn open_commit_file(&self, relative_path: &str, line: Option<u32>, cx: &mut Context<Self>) {
        let Some(modal) = self.git_panel_commit_diff.as_ref() else {
            return;
        };
        let path = modal.workspace.join(relative_path);
        match self.preferred_file_app() {
            Some(app) => crate::platform::open_file_in_app(&path, line, app, cx),
            None => crate::platform::open_with_default_app(&path, cx),
        }
    }

    /// "Open in <app>" for the file header's button, naming the resolved
    /// target when one is installed.
    fn open_commit_file_tooltip(&self) -> String {
        match self.preferred_file_app() {
            Some(app) => tr!("git_panel.open_file_in", app = app.label),
            None => tr!("git_panel.open_file"),
        }
    }
}

enum GitPanelPrimary {
    Sync,
    Commit,
    CommitUnstagedPrompt,
    Push,
    Busy,
    Unavailable,
}

impl Waku {
    /// [`WakuPane`] delegate for the Git-panel island — same slot, width, and
    /// slide as the right panel.
    pub(super) fn git_panel_pane_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_git_panel(self.right_panel_content_width, window, cx)
            .into_any_element()
    }

    pub(super) fn render_git_panel(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("git-panel")
            .debug_selector(|| "git-panel".into())
            .track_focus(&if self.git_panel_visible {
                self.right_panel_focus.clone()
            } else {
                self.git_tab_focus(cx)
            })
            .key_context(PANEL_CONTEXT)
            .on_action(cx.listener(|this, _: &FocusCommitSearch, window, cx| {
                if !this.focus_git_commit_search(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &GitPanelPrimaryAction, _, cx| {
                this.run_git_panel_primary(cx);
            }))
            .on_action(cx.listener(|this, _: &DismissGitPanelModal, _, cx| {
                this.dismiss_git_panel_modal(cx);
            }))
            .w(px(width))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .min_w_0()
            .bg(theme.surface)
            .relative()
            .when(self.git_panel_visible, |element| {
                element
                    .border_l(hairline())
                    .border_color(theme.separator)
                    .child(self.render_git_panel_header(window, cx))
                    .child(self.render_panel_resize_handle(
                        "git-panel-resize-handle",
                        PanelResizeTarget::RightPanel,
                        cx,
                    ))
            })
            .when_some(self.boss_git_panel_key(), |element, key| {
                let label = self
                    .git_panel
                    .as_ref()
                    .and_then(|panel| {
                        self.state.projects.iter().find(|project| {
                            project.path == panel.workspace
                                && self.daemons.project_owner(project.id) == key
                        })
                    })
                    .map(|project| project.display_name().to_owned())
                    .unwrap_or_else(|| tr!("git_panel.choose_project"));
                element.child(
                    div()
                        .id("boss-git-project")
                        .track_focus(&self.transcript_control_focus("boss-git-project", cx))
                        .tab_index(0)
                        .px(px(12.0))
                        .h(px(30.0))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.overlay))
                        .child(div().min_w_0().truncate().child(label))
                        .child(icon("icons/chevron-down.svg", 12.0, theme.text_secondary))
                        .on_activation(cx, |this, window, cx| {
                            this.open_boss_git_project_switcher(window, cx)
                        }),
                )
            })
            .when(
                self.git_panel.as_ref().is_some_and(|panel| {
                    !panel.commits_from_base || self.git_commit_overview_visible()
                }),
                |element| element.child(self.render_git_panel_top(width, window, cx)),
            )
            .child(self.render_git_panel_body(width, cx))
    }

    fn render_git_panel_header(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let header = div()
            .id("git-panel-header")
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .pl(px(12.0))
            .pr(px(14.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .border_b(hairline())
            .border_color(theme.separator)
            .child(icon("icons/git-branch.svg", 13.0, theme.text_tertiary))
            .child(
                div()
                    .ui_text(TextRole::Header)
                    .text_color(theme.text)
                    .child(tr!("git_panel.title")),
            )
            .child(div().flex_1());
        self.window_drag_region(
            header.child(self.render_panel_toggles(cx)).children(
                self.render_client_window_controls(
                    super::window_chrome::WindowControlSide::Right,
                    window,
                    cx,
                ),
            ),
            cx,
        )
        .into_any_element()
    }

    /// The commit box: the message input and the state-aware action button.
    /// The branch the box commits onto heads the commits section instead.
    fn render_git_panel_commit_area(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(panel) = self.git_panel.as_ref() else {
            return div().into_any_element();
        };

        let message_box = div()
            .w_full()
            .min_h(px(56.0))
            .max_h(px(112.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .border(hairline())
            .border_color(theme.border)
            .bg(theme.inset)
            .text_size(sp(13.0))
            .line_height(sp(18.0))
            .text_color(theme.text)
            .child(panel.message.clone());

        div()
            .flex_none()
            .px(px(10.0))
            .pt(px(10.0))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .border_b(hairline())
            .border_color(theme.separator)
            .child(message_box)
            .child(self.render_git_panel_action_button(cx))
            .when_some(
                panel
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.land_target.clone()),
                |area, target| area.child(self.render_git_panel_land_button(&target, cx)),
            )
            .when_some(panel.error.clone(), |area, error| {
                area.child(
                    div()
                        .text_size(sp(12.0))
                        .line_height(sp(16.0))
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .into_any_element()
    }

    /// The one button: Sync while behind upstream, Commit on a dirty tree,
    /// Push on a clean ahead one — and the pending label while any of them
    /// runs. Focusable, and ⌘↩ works from the message input.
    fn render_git_panel_action_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let primary = self.git_panel_primary();
        let pending_label = self
            .git_panel_operation
            .as_ref()
            .filter(|operation| {
                self.git_panel
                    .as_ref()
                    .is_some_and(|panel| panel.workspace == operation.workspace)
            })
            .map(|operation| operation.pending.label());
        let behind = self
            .git_panel
            .as_ref()
            .and_then(|panel| panel.snapshot.as_ref())
            .and_then(|snapshot| snapshot.upstream.as_ref())
            .map(|upstream| upstream.behind)
            .unwrap_or(0);
        let enabled = !matches!(
            primary,
            GitPanelPrimary::Busy | GitPanelPrimary::Unavailable
        );

        let (icon_path, label): (AnyElement, String) = if let Some(ref label) = pending_label {
            (
                motion::spin(icon("icons/loader-circle.svg", 12.0, theme.text_secondary))
                    .into_any_element(),
                label.clone(),
            )
        } else {
            match primary {
                GitPanelPrimary::Sync => (
                    icon("icons/rotate-cw.svg", 12.0, theme.text).into_any_element(),
                    tr!("git_panel.sync_changes"),
                ),
                GitPanelPrimary::Commit | GitPanelPrimary::CommitUnstagedPrompt => (
                    icon("icons/git-commit-horizontal.svg", 12.0, theme.text).into_any_element(),
                    tr!("git_panel.commit"),
                ),
                GitPanelPrimary::Push => (
                    icon("icons/cloud-upload.svg", 12.0, theme.text).into_any_element(),
                    tr!("git_panel.push_changes"),
                ),
                // A queued landing or an operation in another checkout blocks
                // the primary action without a pending label for this panel.
                GitPanelPrimary::Busy | GitPanelPrimary::Unavailable => (
                    icon("icons/git-commit-horizontal.svg", 12.0, theme.text_ghost)
                        .into_any_element(),
                    tr!("git_panel.commit"),
                ),
            }
        };

        let mut button = div()
            .id("git-panel-primary")
            .track_focus(
                &self
                    .git_panel
                    .as_ref()
                    .map(|panel| panel.action_focus.clone())
                    .unwrap_or_else(|| cx.focus_handle()),
            )
            .when(enabled, |button| button.tab_index(0))
            .h(px(30.0))
            .w_full()
            .rounded(px(8.0))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .px(px(10.0))
            .cursor_default()
            .text_size(sp(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if enabled {
                theme.text
            } else {
                theme.text_ghost
            })
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(icon_path)
            .child(label);
        if enabled {
            button = button
                .bg(theme.overlay)
                .hover(|style| style.bg(theme.overlay_strong))
                .active(|style| style.opacity(0.8))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.run_git_panel_primary(cx);
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.run_git_panel_primary(cx);
                        cx.stop_propagation();
                    }
                }));
        } else {
            button = button.bg(theme.inset);
        }
        // The ⌘↩ chip — the binding fires whichever primary the button is
        // showing — plus Sync's trailing count and down arrow, pinned right
        // so the icon and label stay centered.
        if enabled && pending_label.is_none() {
            let mut accessory = div()
                .absolute()
                .right(px(6.0))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .h(px(18.0))
                        .px(px(6.0))
                        .rounded(px(9.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border(hairline())
                        .border_color(theme.border)
                        .bg(theme.surface)
                        .text_size(sp(11.0))
                        .text_color(theme.text_secondary)
                        .child(crate::platform::primary_shortcut("⌘↩", "Ctrl+Enter")),
                );
            if matches!(primary, GitPanelPrimary::Sync) {
                accessory = accessory
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .text_color(theme.text_tertiary)
                            .child(behind.to_string()),
                    )
                    .child(icon("icons/arrow-down.svg", 11.0, theme.text_tertiary));
            }
            button = button.child(accessory);
        }
        button.into_any_element()
    }

    /// The land affordance under the action button: rebase onto the base
    /// branch and fast-forward it. Quieter than the primary action — landing
    /// is deliberate, not the default next step — and gated by a
    /// confirmation naming the base it rewrites, since the worktree is not
    /// the only checkout it touches. Disabled while any panel operation is
    /// in flight.
    fn render_git_panel_land_button(
        &self,
        target: &LandTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let landing = self
            .git_panel_operation
            .as_ref()
            .is_some_and(|operation| operation.pending == GitPanelPending::Landing);
        let own = self.git_panel.as_ref().and_then(|panel| {
            self.landing_operations
                .iter()
                .find(|(_, entry)| entry.operation.workspace == panel.workspace)
        });
        let landing = landing || own.is_some();
        let enabled = self.git_panel_operation.is_none() && own.is_none();
        let mut button = div()
            .id("git-panel-land")
            .track_focus(
                &self
                    .git_panel
                    .as_ref()
                    .map(|panel| panel.land_focus.clone())
                    .unwrap_or_else(|| cx.focus_handle()),
            )
            .when(enabled, |button| button.tab_index(0))
            .h(px(28.0))
            .w_full()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .px(px(10.0))
            .cursor_default()
            .text_size(sp(12.5))
            .text_color(if enabled {
                theme.text_secondary
            } else {
                theme.text_ghost
            })
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(if landing {
                motion::spin(icon("icons/loader-circle.svg", 12.0, theme.text_tertiary))
            } else {
                icon("icons/git-merge.svg", 12.0, theme.text_tertiary).into_any_element()
            })
            .child(if landing {
                own.map(|(id, _)| self.landing_label(*id))
                    .unwrap_or_else(|| tr!("git_panel.landing"))
            } else {
                tr!("git_panel.land_onto", base = target.branch.clone())
            });
        if enabled {
            let click_target = target.clone();
            let key_target = target.clone();
            button = button
                .bg(theme.inset)
                .hover(|style| style.bg(theme.overlay))
                .active(|style| style.opacity(0.8))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git_panel_land_prompt = Some(click_target.clone());
                    cx.notify();
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.git_panel_land_prompt = Some(key_target.clone());
                        cx.notify();
                        cx.stop_propagation();
                    }
                }));
        }
        button.into_any_element()
    }

    pub(super) fn compact_git_panel(&self, cx: &App) -> bool {
        !self.git_commit_overview_visible()
            && self.landing_panel_rows.is_empty()
            && self.git_panel.as_ref().is_some_and(|panel| {
                !panel.expand_clean
                    && panel.error.is_none()
                    && panel.message.read(cx).content().is_empty()
                    && panel.snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.staged.is_empty() && snapshot.unstaged.is_empty()
                    })
            })
    }

    pub(super) fn toggle_git_history_size(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.git_panel.as_mut() {
            panel.history_maximized = !panel.history_maximized;
            cx.notify();
        }
    }

    /// The region above the commit log: the commit box and working-tree
    /// changes, or the open commit's file tree. Compact and maximized
    /// layouts temporarily override the saved divider position.
    fn render_git_panel_top(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let height = fitted_git_panel_top_height(
            f32::from(window.viewport_size().height),
            self.git_panel_top_height,
        );
        let maximized = self
            .git_panel
            .as_ref()
            .is_some_and(|panel| panel.history_maximized);
        let compact = self.compact_git_panel(cx);
        let content = if maximized {
            div().h(px(10.0)).into_any_element()
        } else if compact {
            let panel = self.git_panel.as_ref().unwrap();
            div()
                .id("git-clean-panel")
                .debug_selector(|| "git-clean-panel".into())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(10.0))
                .child(
                    div()
                        .id("git-expand-clean")
                        .track_focus(&self.transcript_control_focus("git-expand-clean", cx))
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .h(px(28.0))
                        .gap(px(6.0))
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.overlay))
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(icon("icons/chevron-right.svg", 12.0, theme.text_secondary))
                        .child(tr!("git_panel.clean"))
                        .on_activation(cx, |this, window, cx| {
                            if let Some(panel) = this.git_panel.as_mut() {
                                panel.expand_clean = true;
                                window.focus(&panel.message.read(cx).focus(), cx);
                                cx.notify();
                            }
                        }),
                )
                .when(
                    !matches!(self.git_panel_primary(), GitPanelPrimary::Unavailable),
                    |area| area.child(self.render_git_panel_action_button(cx)),
                )
                .when_some(
                    panel
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.land_target.as_ref()),
                    |area, target| area.child(self.render_git_panel_land_button(target, cx)),
                )
                .into_any_element()
        } else if self.git_commit_overview_visible() {
            self.render_git_panel_commit_tree(cx)
        } else {
            let scroll = self
                .git_panel
                .as_ref()
                .map(|panel| panel.changes_scroll.clone())
                .unwrap_or_default();
            let scrollbar_state = self
                .git_panel
                .as_ref()
                .map(|panel| panel.changes_scrollbar.clone())
                .unwrap_or_else(ScrollbarState::new);
            let wheel = scroll.clone();
            let mut inner = div()
                .w_full()
                .flex()
                .flex_col()
                .child(self.render_landing_queue(cx))
                .child(self.render_git_panel_commit_area(cx));
            if let Some(snapshot) = self
                .git_panel
                .as_ref()
                .and_then(|panel| panel.snapshot.as_ref())
                && (!snapshot.staged.is_empty() || !snapshot.unstaged.is_empty())
            {
                inner = inner.child(self.render_git_panel_changes(snapshot, width, window, cx));
            }
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .relative()
                .child(
                    div()
                        .id("git-panel-top")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                        .child(inner),
                )
                .child(scrollbar::edge_fade(
                    scroll.clone(),
                    scrollbar::FadeEdge::Top,
                    theme.surface,
                ))
                .child(scrollbar::edge_fade(
                    scroll.clone(),
                    scrollbar::FadeEdge::Bottom,
                    theme.surface,
                ))
                .child(scrollbar::vertical(&scroll, &scrollbar_state))
                .into_any_element()
        };
        div()
            .flex_none()
            .when(!compact && !maximized, |area| area.h(px(height)))
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .border_b(hairline())
            .border_color(theme.separator)
            .child(content)
            .child(self.render_panel_resize_handle(
                "git-panel-top-resize-handle",
                PanelResizeTarget::GitPanelTop,
                cx,
            ))
            .into_any_element()
    }

    /// The paged commit list under the top region, or the panel's empty and
    /// non-repository states.
    fn render_git_panel_body(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(panel) = self.git_panel.as_ref() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .text_center()
                .text_size(sp(12.5))
                .text_color(theme.text_tertiary)
                .child(if self.boss_git_panel_key().is_some() {
                    tr!("git_panel.no_project")
                } else {
                    tr!("git_panel.no_task")
                })
                .into_any_element();
        };
        if !panel.commit_search.active() && !(panel.commits_from_base && panel.error.is_some()) {
            self.ensure_more_git_panel_commits(cx);
        }
        let Some(panel) = self.git_panel.as_ref() else {
            return div().flex_1().into_any_element();
        };

        let mut body = div().flex_1().min_h_0().flex().flex_col();
        match panel.snapshot.as_ref() {
            None if panel.commits_from_base => {
                if let Some(error) = &panel.error {
                    body = body.child(
                        div()
                            .p(px(10.0))
                            .text_size(sp(12.0))
                            .text_color(theme.danger)
                            .child(error.clone()),
                    );
                }
            }
            None if panel.snapshot_loading && panel.error.is_none() => {
                body = body.child(div().flex_1().flex().items_center().justify_center().child(
                    motion::spin(icon("icons/loader-circle.svg", 14.0, theme.text_tertiary)),
                ));
            }
            None => {
                body = body.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(24.0))
                        .text_center()
                        .text_size(sp(12.5))
                        .text_color(theme.text_tertiary)
                        .child(tr!("git_panel.not_a_repository")),
                );
            }
            Some(_) => {}
        }
        body.child(self.render_git_panel_commits(width, cx))
            .into_any_element()
    }

    fn git_panel_section_label(label: String, theme: &Theme) -> AnyElement {
        div()
            .h(px(24.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .text_size(sp(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_tertiary)
            .child(label)
            .into_any_element()
    }

    /// The two change groups: unstaged files (untracked included) first, then
    /// a labeled Staged section whenever anything is staged. Rendered inside
    /// the top region's shared scroll — the region owns the chrome.
    fn render_git_panel_changes(
        &self,
        snapshot: &GitPanelSnapshot,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let both_sections = !snapshot.staged.is_empty();
        let mut list = div().w_full().flex().flex_col();
        if !snapshot.unstaged.is_empty() {
            if both_sections {
                list = list.child(Self::git_panel_section_label(
                    tr!("git_panel.changes"),
                    &theme,
                ));
            }
            for file in &snapshot.unstaged {
                let menu = self.git_panel_file_menu_handle(file, false, cx);
                let row = self.render_git_panel_file_row(file, false, width, &menu, window, cx);
                list = list.child(self.git_panel_file_menu(row, &menu, file, false, cx));
            }
        }
        if both_sections {
            list = list.child(Self::git_panel_section_label(
                tr!("git_panel.staged"),
                &theme,
            ));
            for file in &snapshot.staged {
                let menu = self.git_panel_file_menu_handle(file, true, cx);
                let row = self.render_git_panel_file_row(file, true, width, &menu, window, cx);
                list = list.child(self.git_panel_file_menu(row, &menu, file, true, cx));
            }
        }
        list.into_any_element()
    }

    /// One menu per `(path, staged)` row — the same per-row site the sidebar
    /// gives sessions, so each card's items close over its own file.
    fn git_panel_file_menu_handle(
        &self,
        file: &GitFileChange,
        staged: bool,
        cx: &mut Context<Self>,
    ) -> ContextMenuHandle {
        self.menu_handle(
            format!("git-panel-file-menu-{}-{}", staged as u8, file.path),
            cx,
        )
    }

    /// The row's right-click menu — open the diff, the working file, or its
    /// committed blob; then stage/discard/ignore; then Finder and the Files
    /// surface. Items that need the file on disk grey out for a deleted row,
    /// and "Open File (HEAD)" for a blob HEAD cannot name.
    fn git_panel_file_menu(
        &self,
        row: Stateful<Div>,
        menu: &ContextMenuHandle,
        file: &GitFileChange,
        staged: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = file.path.clone();
        let untracked = file.untracked;
        let deleted = file.status.starts_with('D');
        let has_head_blob =
            !untracked && !matches!(file.status.chars().next(), Some('A' | 'C' | 'R'));
        let can_reveal = !deleted
            && self
                .git_panel
                .as_ref()
                .is_some_and(|panel| !self.is_remote_path(&panel.workspace.join(&file.path)));
        let menu_id = SharedString::from(format!(
            "git-panel-file-menu-card-{}-{}",
            staged as u8, file.path
        ));
        let menu = menu.clone();
        let waku = cx.entity().downgrade();
        context_menu(div().w_full().child(row), menu_id, &menu, move |cx| {
            let mut items = Vec::new();
            if has_head_blob {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(MenuItem::new(
                    tr!("git_panel.file_history"),
                    move |window, cx| {
                        let _ = waku.update(cx, |this, cx| {
                            this.show_git_history(Some(path.clone()), window, cx)
                        });
                    },
                ));
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(MenuItem::new(
                    tr!("git_panel.open_changes"),
                    move |window, cx| {
                        waku.update(cx, |this, cx| {
                            this.open_git_panel_file_in_review(path.clone(), staged, window, cx);
                        })
                        .ok();
                    },
                ));
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(
                    MenuItem::new(tr!("git_panel.open_file"), move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.open_right_panel_file(path.clone(), cx);
                        })
                        .ok();
                    })
                    .disabled(deleted),
                );
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(
                    MenuItem::new(tr!("git_panel.open_file_head"), move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.open_right_panel_surface(
                                RightPanelSurface::FileAtRef {
                                    path: path.clone(),
                                    git_ref: "HEAD".to_owned(),
                                },
                                cx,
                            );
                        })
                        .ok();
                    })
                    .disabled(!has_head_blob),
                );
            }
            items.push(MenuItem::Separator);
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(MenuItem::new(
                    tr!("git_panel.discard_changes"),
                    move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.git_panel_discard_prompt = Some(GitPanelDiscard {
                                path: path.clone(),
                                // A path HEAD never knew is deleted, not
                                // restored — the same arm `discard` takes for
                                // `??` rows and staged adds.
                                untracked: untracked || !has_head_blob,
                            });
                            cx.notify();
                        })
                        .ok();
                    },
                ));
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(MenuItem::new(
                    if staged {
                        tr!("git_panel.unstage_changes")
                    } else {
                        tr!("git_panel.stage_changes")
                    },
                    move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.stage_git_panel_file(path.clone(), staged, cx);
                        })
                        .ok();
                    },
                ));
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(MenuItem::new(
                    tr!("git_panel.add_to_gitignore"),
                    move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.ignore_git_panel_file(path.clone(), cx);
                        })
                        .ok();
                    },
                ));
            }
            items.push(MenuItem::Separator);
            if can_reveal {
                let absolute = waku
                    .read_with(cx, |this, _| {
                        this.git_panel
                            .as_ref()
                            .map(|panel| panel.workspace.join(&path))
                    })
                    .ok()
                    .flatten();
                if let Some(absolute) = absolute {
                    items.push(
                        MenuItem::new(tr!("common.reveal_in_finder"), move |_, cx| {
                            crate::platform::reveal_in_file_manager(&absolute, cx);
                        })
                        .icon("icons/folder-open.svg"),
                    );
                }
            }
            {
                let (waku, path) = (waku.clone(), path.clone());
                items.push(
                    MenuItem::new(tr!("git_panel.reveal_in_files"), move |_, cx| {
                        waku.update(cx, |this, cx| {
                            this.reveal_right_panel_file_in_tree(path.clone(), cx);
                        })
                        .ok();
                    })
                    .disabled(deleted),
                );
            }
            items
        })
    }

    /// The open commit's file tree, standing in for the commit box and
    /// changes sections while the expanded view is up. Picking a file
    /// top-anchors its header in the diff column.
    fn render_git_panel_commit_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(modal) = self.git_panel_commit_diff.as_ref() else {
            return div().into_any_element();
        };
        let list = match &modal.state {
            GitPanelCommitDiffState::Loading => div()
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    12.0,
                    theme.text_tertiary,
                )))
                .into_any_element(),
            GitPanelCommitDiffState::Failed(_) => div().into_any_element(),
            GitPanelCommitDiffState::Ready(snapshot) => {
                if snapshot.files.is_empty() {
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(tr!("diff.no_changes"))
                        .into_any_element()
                } else {
                    let rows = right_panel::review_diff_tree_rows(
                        &snapshot.files,
                        &modal.expanded_paths,
                        "",
                    );
                    let mut list = div().w_full().flex().flex_col().py(px(2.0));
                    for row in &rows {
                        list = list.child(self.render_git_panel_tree_row(row, cx));
                    }
                    list.into_any_element()
                }
            }
        };
        let scroll = modal.tree_scroll.clone();
        let wheel = scroll.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .child(Self::git_panel_section_label(
                tr!("git_panel.files"),
                &theme,
            ))
            .child(
                div()
                    .id("git-panel-commit-tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                    .child(list),
            )
            .child(scrollbar::vertical(&scroll, &modal.tree_scrollbar))
            .into_any_element()
    }

    fn render_git_panel_tree_row(
        &self,
        row: &right_panel::ReviewDiffTreeRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        match row {
            right_panel::ReviewDiffTreeRow::Directory {
                path,
                name,
                depth,
                expanded,
            } => {
                let path = path.clone();
                let path_for_key = path.clone();
                let focus = self.transcript_control_focus(format!("git-panel-tree-dir-{path}"), cx);
                div()
                    .id(SharedString::from(format!("git-panel-tree-dir-{path}")))
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(GIT_PANEL_FILE_ROW_HEIGHT))
                    .pl(px(10.0 + *depth as f32 * 14.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_default()
                    .hover(|style| style.bg(theme.overlay))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(icon(
                        if *expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        10.0,
                        theme.text_ghost,
                    ))
                    .child(icon("icons/folder.svg", 12.0, theme.text_tertiary))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_git_panel_tree_directory(path.clone(), cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_git_panel_tree_directory(path_for_key.clone(), cx);
                            cx.stop_propagation();
                        }
                    }))
                    .into_any_element()
            }
            right_panel::ReviewDiffTreeRow::File { file_index, depth } => {
                let Some(modal) = self.git_panel_commit_diff.as_ref() else {
                    return div().into_any_element();
                };
                let Some(file) = modal
                    .state
                    .snapshot()
                    .and_then(|snapshot| snapshot.files.get(*file_index))
                else {
                    return div().into_any_element();
                };
                let selected = modal.selected_file == Some(*file_index);
                let path = file.path.clone();
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                let (status, status_color) = match file.status {
                    crate::review_diff::FileStatus::Added => ("A", theme.success),
                    crate::review_diff::FileStatus::Modified => ("M", theme.warning),
                    crate::review_diff::FileStatus::Deleted => ("D", theme.danger),
                    crate::review_diff::FileStatus::Binary => ("B", theme.text_tertiary),
                };
                let file_index = *file_index;
                let focus =
                    self.transcript_control_focus(format!("git-panel-tree-file-{path}"), cx);
                div()
                    .id(SharedString::from(format!("git-panel-tree-file-{path}")))
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(GIT_PANEL_FILE_ROW_HEIGHT))
                    .pl(px(10.0 + *depth as f32 * 14.0 + 16.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_default()
                    .when(selected, |row| row.bg(theme.overlay_strong))
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(theme.overlay))
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                    })
                    .child(file_icon(right_panel::file_icon_for_path(&path), 12.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(status_color)
                            .child(status),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_git_panel_commit_file(file_index, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.select_git_panel_commit_file(file_index, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn toggle_git_panel_tree_directory(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(modal) = self.git_panel_commit_diff.as_mut() else {
            return;
        };
        if !modal.expanded_paths.remove(&path) {
            modal.expanded_paths.insert(path);
        }
        cx.notify();
    }

    fn toggle_git_panel_commit_files(&mut self, file_index: Option<usize>, cx: &mut Context<Self>) {
        let Some(modal) = self.git_panel_commit_diff.as_mut() else {
            return;
        };
        let Some(snapshot) = modal.state.snapshot().cloned() else {
            return;
        };
        match file_index {
            Some(index) => {
                if !modal.collapsed_files.remove(&index) {
                    modal.collapsed_files.insert(index);
                }
            }
            None if !snapshot.files.is_empty()
                && modal.collapsed_files.len() == snapshot.files.len() =>
            {
                modal.collapsed_files.clear();
            }
            None => {
                modal.collapsed_files = (0..snapshot.files.len()).collect();
            }
        }
        modal.visible_line_indexes = snapshot
            .lines
            .iter()
            .enumerate()
            .filter_map(|(line_index, line)| {
                (!modal.collapsed_files.contains(&line.file_index)
                    || matches!(&line.kind, crate::review_diff::LineKind::FileHeader))
                .then_some(line_index)
            })
            .collect();
        modal.list_state.reset(modal.visible_line_indexes.len());
        cx.notify();
    }

    fn select_git_panel_commit_file(&mut self, file_index: usize, cx: &mut Context<Self>) {
        let Some(modal) = self.git_panel_commit_diff.as_mut() else {
            return;
        };
        modal.selected_file = Some(file_index);
        if let Some(line) = modal
            .state
            .snapshot()
            .and_then(|snapshot| snapshot.files.get(file_index))
            .and_then(|file| file.diff_line)
        {
            // Top-anchor the file's header so its diff body is immediately
            // visible, the same jump the Review panel's tree makes.
            modal.list_state.scroll_to(gpui::ListOffset {
                item_ix: modal
                    .visible_line_indexes
                    .iter()
                    .position(|&visible| visible == line)
                    .unwrap_or(0),
                offset_in_item: px(0.0),
            });
        }
        cx.notify();
    }

    /// A changed-file row: status letter, icon, path, counts, the stage or
    /// unstage button — and, once the hover dwell opens it, the diff preview
    /// floating just past the panel's left edge.
    fn render_git_panel_file_row(
        &self,
        file: &GitFileChange,
        staged: bool,
        width: f32,
        menu: &ContextMenuHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let path = file.path.clone();
        let status_color = match file.status.chars().next().unwrap_or('M') {
            'A' | '?' => theme.success,
            'D' => theme.danger,
            'R' | 'C' => theme.accent,
            _ => theme.warning,
        };
        let focus = self
            .transcript_control_focus(format!("git-panel-file-{}-{}", staged as u8, file.path), cx);
        let action_icon = if staged {
            "icons/minus.svg"
        } else {
            "icons/plus.svg"
        };
        let action_tooltip = if staged {
            tr!("git_panel.unstage")
        } else {
            tr!("git_panel.stage")
        };
        let action_focus = self.transcript_control_focus(
            format!("git-panel-file-action-{}-{}", staged as u8, file.path),
            cx,
        );
        let row_hovered = self
            .git_panel_hover
            .as_ref()
            .is_some_and(|hover| hover.targets(&file.path, staged));
        let popover = (row_hovered
            && self
                .git_panel_hover
                .as_ref()
                .is_some_and(|hover| hover.open))
        .then(|| self.render_git_panel_file_popover(width, window, cx))
        .flatten();

        let path_for_action = path.clone();
        let path_for_action_key = path.clone();
        let path_for_hover = path.clone();
        let path_for_click = path.clone();
        let menu_for_key = menu.clone();
        div()
            .id(SharedString::from(format!(
                "git-panel-file-{}-{}",
                staged as u8, file.path
            )))
            .relative()
            .track_focus(&focus)
            .tab_index(0)
            .h(px(GIT_PANEL_FILE_ROW_HEIGHT))
            .pl(px(10.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_default()
            .ui_text(TextRole::RowTitle)
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(
                div()
                    .w(px(14.0))
                    .flex_none()
                    .text_size(sp(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_color)
                    .child(file.status.clone()),
            )
            .child(file_icon(right_panel::file_icon_for_path(&file.path), 13.0))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "git-panel-file-path-{}-{}",
                        staged as u8, file.path
                    )))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme.text_secondary)
                    .tooltip(Tooltip::text(file.path.clone()))
                    .child(file.path.clone()),
            )
            .when(!file.untracked, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(sp(11.0))
                        .text_color(theme.success)
                        .child(format!("+{}", file.additions)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(sp(11.0))
                        .text_color(theme.danger)
                        .child(format!("-{}", file.deletions)),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!(
                        "git-panel-file-action-{}-{}",
                        staged as u8, file.path
                    )))
                    .track_focus(&action_focus)
                    .tab_index(0)
                    .size(px(20.0))
                    .flex_none()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .hover(|style| style.bg(theme.overlay_strong))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .tooltip(Tooltip::text(action_tooltip))
                    .child(icon(action_icon, 11.0, theme.text_tertiary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stage_git_panel_file(path_for_action.clone(), staged, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.stage_git_panel_file(path_for_action_key.clone(), staged, cx);
                            cx.stop_propagation();
                        }
                    })),
            )
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                this.git_panel_file_row_hovered(path_for_hover.clone(), staged, *hovered, cx);
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_git_panel_file_in_review(path_for_click.clone(), staged, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.open_git_panel_file_in_review(path.clone(), staged, window, cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                    menu_for_key.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(popover)
    }

    /// The floating diff preview for a hovered file row. Its surface measures
    /// wider than the card — the trailing spacer sits inside the panel — so
    /// right alignment parks the card just past the panel's left edge.
    fn render_git_panel_file_popover(
        &self,
        panel_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hover = self.git_panel_hover.as_ref()?;
        if !hover.open {
            return None;
        }
        let theme = Theme::current(cx);
        let path = hover.path.clone();
        let staged = hover.staged;
        let body = match self.git_panel_file_diffs.get(&(path.clone(), staged)) {
            None | Some(GitPanelFileDiff::Loading) => {
                transcript_view::changed_files_diff_message(tr!("diff.loading"), &theme)
            }
            Some(GitPanelFileDiff::Failed(error)) => {
                transcript_view::changed_files_diff_message(error.to_string(), &theme)
            }
            Some(GitPanelFileDiff::Ready { snapshot }) => {
                if snapshot
                    .lines
                    .iter()
                    .all(|line| matches!(line.kind, crate::review_diff::LineKind::FileHeader))
                {
                    transcript_view::changed_files_diff_message(tr!("diff.no_changes"), &theme)
                } else {
                    let code_family = crate::fonts::current(cx).code;
                    let style = right_panel::DiffRowStyle::activity(
                        self.state.code_font_size,
                        code_family.clone(),
                    );
                    let scroll = hover.scroll_handle.clone();
                    let mut rows = div().w_full().min_w_0().flex().flex_col();
                    for (index, line) in snapshot.lines.iter().enumerate() {
                        let row = match &line.kind {
                            crate::review_diff::LineKind::FileHeader => continue,
                            crate::review_diff::LineKind::Gap(gap) => {
                                transcript_view::activity_diff_break_row(
                                    Some(tr!("diff.unmodified_lines", count = gap.count())),
                                    code_family.clone(),
                                    &theme,
                                )
                            }
                            crate::review_diff::LineKind::HunkHeader
                            | crate::review_diff::LineKind::Meta => {
                                transcript_view::activity_diff_break_row(
                                    (!line.content.is_empty()).then(|| line.content.clone()),
                                    code_family.clone(),
                                    &theme,
                                )
                            }
                            crate::review_diff::LineKind::Context
                            | crate::review_diff::LineKind::Addition
                            | crate::review_diff::LineKind::Deletion => {
                                right_panel::render_diff_code_row(
                                    line,
                                    index,
                                    &format!("git-panel-diff-{staged}-{path}"),
                                    &self.transcript_selection,
                                    style.clone(),
                                    &theme,
                                )
                            }
                        };
                        rows = rows.child(row);
                    }
                    let wheel = scroll.clone();
                    div()
                        .w_full()
                        .min_h_0()
                        .relative()
                        .max_h(px(GIT_PANEL_DIFF_MAX_HEIGHT))
                        .pb(px(GIT_PANEL_DIFF_CARD_RADIUS))
                        .child(
                            div()
                                .id("git-panel-file-diff-scroll")
                                .w_full()
                                .min_h_0()
                                .max_h(px(GIT_PANEL_DIFF_MAX_HEIGHT - GIT_PANEL_DIFF_CARD_RADIUS))
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                                .child(rows),
                        )
                        // The bar rides a layer that ends at the scroll
                        // viewport's bottom edge, so its thumb cannot paint
                        // into the card's corner curve either.
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .bottom(px(GIT_PANEL_DIFF_CARD_RADIUS))
                                .child(scrollbar::vertical(&scroll, &hover.scrollbar)),
                        )
                        .into_any_element()
                }
            }
        };
        let file = self
            .git_panel
            .as_ref()
            .and_then(|panel| panel.snapshot.as_ref())
            .and_then(|snapshot| {
                let files = if staged {
                    &snapshot.staged
                } else {
                    &snapshot.unstaged
                };
                files.iter().find(|file| file.path == path)
            })
            .cloned();
        let card = div()
            .id("git-panel-file-diff-card")
            .on_hover(cx.listener(|this, hovering, _, cx| {
                this.git_panel_file_card_hovered(*hovering, cx);
            }))
            .overflow_hidden()
            .rounded(px(GIT_PANEL_DIFF_CARD_RADIUS))
            .border(hairline())
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(30.0))
                    .flex_none()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .border_b(hairline())
                    .border_color(theme.separator)
                    .child(file_icon(right_panel::file_icon_for_path(&path), 13.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(path.clone()),
                    )
                    .when_some(file, |header, file| {
                        header
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(sp(11.0))
                                    .text_color(theme.success)
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(sp(11.0))
                                    .text_color(theme.danger)
                                    .child(format!("-{}", file.deletions)),
                            )
                    }),
            )
            .child(body);
        Some(git_panel_hover_card(card, panel_width, window))
    }

    /// The branch the commit box writes to, with its upstream counts — moved
    /// out of the commit area to head the list it describes.
    fn git_panel_branch_row(snapshot: &GitPanelSnapshot, theme: &Theme) -> AnyElement {
        let mut row = div()
            .h(px(24.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(icon("icons/git-branch.svg", 11.0, theme.text_tertiary))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(snapshot.branch.clone()),
            );
        if let Some(upstream) = snapshot.upstream.as_ref() {
            row = row.child(div().flex_1()).children(
                [
                    (upstream.behind, "icons/arrow-down.svg"),
                    (upstream.ahead, "icons/arrow-up.svg"),
                ]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, icon_path)| {
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(icon(icon_path, 10.0, theme.text_tertiary))
                        .child(count.to_string())
                        .into_any_element()
                }),
            );
        } else {
            row = row.child(div().flex_1());
        }
        row.into_any_element()
    }

    /// The collapsible upstream section heading the log: the tracking ref's
    /// name with its ahead/behind counts, and on expand the commits a pull
    /// would bring in.
    fn render_git_panel_upstream_section(
        &self,
        upstream: &UpstreamStatus,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(panel) = self.git_panel.as_ref() else {
            return div().into_any_element();
        };
        let expanded = panel.upstream_expanded;
        let focus = self.transcript_control_focus("git-panel-upstream-header", cx);
        let header = div()
            .id("git-panel-upstream-header")
            .track_focus(&focus)
            .tab_index(0)
            .h(px(24.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_default()
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(icon(
                if expanded {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                10.0,
                theme.text_ghost,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(upstream.name.clone()),
            )
            .child(div().flex_1())
            .children(
                [
                    (upstream.behind, "icons/arrow-down.svg"),
                    (upstream.ahead, "icons/arrow-up.svg"),
                ]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, icon_path)| {
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(icon(icon_path, 10.0, theme.text_tertiary))
                        .child(count.to_string())
                        .into_any_element()
                }),
            )
            .on_activation(cx, |this, _, cx| {
                this.toggle_git_panel_upstream(cx);
            });
        let mut section = div().flex().flex_col().child(header);
        if expanded {
            for (index, entry) in panel.upstream_commits.iter().enumerate() {
                section = section.child(self.render_git_panel_commit_row(
                    entry,
                    index,
                    false,
                    None,
                    width,
                    "git-panel-upstream-commit",
                    cx,
                ));
            }
            if panel.upstream_commits_loading {
                section = section.child(
                    div()
                        .h(px(30.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(motion::spin(icon(
                            "icons/loader-circle.svg",
                            12.0,
                            theme.text_tertiary,
                        ))),
                );
            } else if panel.upstream_commits.is_empty() {
                section = section.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_size(sp(12.0))
                        .text_color(theme.text_tertiary)
                        .child(tr!("git_panel.up_to_date")),
                );
            }
        }
        section.into_any_element()
    }

    fn previewing_git_base(&self) -> bool {
        self.git_panel
            .as_ref()
            .is_some_and(|panel| panel.commits_from_base)
    }

    pub(super) fn git_panel_origin(&self) -> Option<&str> {
        let panel = self.git_panel.as_ref()?;
        if panel.commits_from_base {
            self.selected_branch_snapshot()?.origin_url.as_deref()
        } else {
            panel.snapshot.as_ref()?.origin_url.as_deref()
        }
    }

    fn preview_base_label(&self, panel: &GitPanelState) -> String {
        panel
            .commit_base
            .clone()
            .or_else(|| {
                let snapshot = self.selected_branch_snapshot()?;
                // Worktree creation uses origin/HEAD even when its local branch is missing.
                if let Some(remote) = &snapshot.remote_default
                    && snapshot.default_branch.as_ref() != Some(remote)
                {
                    return Some(format!("origin/{remote}"));
                }
                snapshot
                    .default_branch
                    .clone()
                    .or_else(|| snapshot.detached_head.clone())
            })
            .unwrap_or_else(|| tr!("git_panel.search_default_base"))
    }

    fn render_git_preview_branch(
        &self,
        panel: &GitPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let handle = self.menu_handle("git-preview-branch", cx);
        let weak = cx.entity().downgrade();
        let id = panel.id;
        let base = self.preview_base_label(panel);
        let current = panel.preview_override.clone();
        let label = current.clone().unwrap_or_else(|| base.clone());
        let branches = self.branch_snapshots.peek(&panel.workspace);
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .pb(px(6.0))
            .child(icon("icons/git-branch.svg", 11.0, theme.text_tertiary))
            .child(
                div()
                    .flex_none()
                    .text_size(sp(12.0))
                    .text_color(theme.text_secondary)
                    .child(if current.is_none() {
                        tr!("git_panel.base_branch")
                    } else {
                        tr!("git_panel.browsing")
                    }),
            )
            .child(dropdown_menu(
                MenuChip::new("git-preview-branch")
                    .label(label.clone())
                    .tooltip(label)
                    .height(px(26.0))
                    .min_w_0()
                    .outlined()
                    .selected(handle.is_open()),
                "git-preview-branch-menu",
                &handle,
                MenuAlign::BelowRight,
                move |_| {
                    let item = |label: String, branch: Option<String>| {
                        let weak = weak.clone();
                        let selected = current == branch;
                        MenuItem::new(label, move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.browse_git_preview(id, branch.clone(), cx)
                            });
                        })
                        .selected(selected)
                    };
                    let mut items = vec![item(
                        format!("{} ({})", base, tr!("git_panel.base_branch")),
                        None,
                    )];
                    if let Some(Ok(Some(snapshot))) = branches.as_deref() {
                        items.extend(
                            snapshot
                                .branches
                                .iter()
                                .filter(|entry| entry.name != base)
                                .map(|entry| item(entry.name.clone(), Some(entry.name.clone()))),
                        );
                    }
                    items
                },
            ))
            .into_any_element()
    }

    fn render_git_commit_search_input(&self, panel: &GitPanelState, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let handle = self.menu_handle("git-commit-search-scope", cx);
        let branch_scope = if panel.commits_from_base {
            panel
                .preview_override
                .clone()
                .unwrap_or_else(|| self.preview_base_label(panel))
        } else {
            panel
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.branch.clone())
                .unwrap_or_default()
        };
        let all_refs = tr!("git_panel.search_all_refs");
        let current = panel.commit_search.all_refs;
        let weak = cx.entity().downgrade();
        let panel_id = panel.id;
        let scope_label = if current {
            all_refs.clone()
        } else {
            branch_scope.clone()
        };
        let clear_focus = self.transcript_control_focus("git-commit-search-clear", cx);
        let scope = dropdown_menu(
            MenuChip::new("git-commit-search-scope")
                .label(scope_label.clone())
                .tooltip(scope_label)
                .height(px(26.0))
                .max_w(px(124.0))
                .outlined()
                .selected(handle.is_open()),
            "git-commit-search-scope-menu",
            &handle,
            MenuAlign::BelowRight,
            move |_| {
                [(false, branch_scope.clone()), (true, all_refs.clone())]
                    .into_iter()
                    .map(|(all_refs, label)| {
                        let weak = weak.clone();
                        MenuItem::new(label, move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if let Some(panel) = this.git_panel.as_mut()
                                    && panel.id == panel_id
                                    && panel.commit_search.all_refs != all_refs
                                {
                                    panel.commit_search.all_refs = all_refs;
                                    this.restart_git_commit_search(Duration::ZERO, cx);
                                }
                            });
                        })
                        .selected(all_refs == current)
                    })
                    .collect()
            },
        );
        div()
            .flex_none()
            .px(px(10.0))
            .pb(px(4.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .h(px(26.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(6.0))
                    .border(hairline())
                    .border_color(theme.border)
                    .bg(theme.inset)
                    .text_size(sp(12.0))
                    .text_color(theme.text)
                    .child(icon("icons/search.svg", 12.0, theme.text_tertiary))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(panel.commit_search.input.clone()),
                    )
                    .when(panel.commit_search.active(), |field| {
                        field.child(
                            div()
                                .id("git-commit-search-clear")
                                .track_focus(&clear_focus)
                                .tab_index(0)
                                .size(px(20.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .aria_label(tr!("git_panel.clear_search"))
                                .tooltip(Tooltip::text(tr!("git_panel.clear_search")))
                                .hover(|style| style.bg(theme.overlay))
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .child(icon("icons/x.svg", 12.0, theme.text_tertiary))
                                .on_activation(cx, |this, window, cx| {
                                    this.clear_git_commit_search(window, cx);
                                }),
                        )
                    }),
            )
            .when_some(panel.commit_search.file.as_ref(), |row, path| {
                row.child(
                    div()
                        .id("git-history-path")
                        .debug_selector(|| "git-history-path".into())
                        .max_w(px(124.0))
                        .truncate()
                        .text_size(sp(12.0))
                        .text_color(theme.text_secondary)
                        .child(
                            Path::new(path)
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        )
                        .tooltip(Tooltip::text(path.clone())),
                )
            })
            .when(panel.commit_search.file.is_none(), |row| row.child(scope))
    }

    fn render_git_commit_search_rows(
        &self,
        search: &GitCommitSearch,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::current(cx);
        let mut rows: Vec<_> = search
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                self.render_git_panel_commit_row(
                    entry,
                    index,
                    false,
                    None,
                    width,
                    "git-search-result",
                    cx,
                )
                .flex_none()
                .when(index == search.selected, |row| {
                    row.bg(theme.focus_highlight()).child(icon(
                        "icons/chevron-right.svg",
                        10.0,
                        theme.text_secondary,
                    ))
                })
                .into_any_element()
            })
            .collect();
        let status = if search.loading {
            Some(tr!("git_panel.searching_commits"))
        } else if search.failed {
            Some(tr!("git_panel.search_failed"))
        } else if rows.is_empty() {
            Some(tr!("git_panel.no_matching_commits"))
        } else {
            None
        };
        if let Some(status) = status {
            rows.push(Self::git_panel_section_label(status, &theme));
        }
        if !search.loading && (search.failed || search.next_offset.is_some()) {
            let focus = self.transcript_control_focus("git-commit-search-more", cx);
            rows.push(
                div()
                    .id("git-commit-search-more")
                    .flex_none()
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .text_size(sp(12.0))
                    .text_color(theme.accent)
                    .hover(|row| row.bg(theme.overlay))
                    .focus_visible(|row| row.bg(theme.focus_highlight()))
                    .child(if search.failed {
                        tr!("common.retry")
                    } else {
                        tr!("git_panel.search_more")
                    })
                    .on_activation(cx, |this, _, cx| {
                        this.fetch_git_commit_search(Duration::ZERO, cx)
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    fn render_git_panel_commits(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(panel) = self.git_panel.as_ref() else {
            return div().into_any_element();
        };
        let search = &panel.commit_search;
        let active = search.active();
        let (scroll, scrollbar_state) = if active {
            (search.scroll.clone(), search.scrollbar.clone())
        } else {
            (
                panel.commits_scroll.clone(),
                panel.commits_scrollbar.clone(),
            )
        };
        let wheel = scroll.clone();
        div()
            .key_context(COMMIT_SEARCH_CONTEXT)
            .on_action(cx.listener(|this, _: &ClearCommitSearch, window, cx| {
                this.clear_git_commit_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConfirmCommitSearch, window, cx| {
                this.confirm_git_commit_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextCommitSearchResult, _, cx| {
                this.move_git_commit_search_selection(1, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousCommitSearchResult, _, cx| {
                this.move_git_commit_search_selection(-1, cx);
            }))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .child(Self::git_panel_section_label(
                tr!("git_panel.commits"),
                &theme,
            ))
            .when(panel.commits_from_base, |section| {
                section.child(self.render_git_preview_branch(panel, cx))
            })
            .when_some(panel.snapshot.as_ref(), |section, snapshot| {
                section.child(Self::git_panel_branch_row(snapshot, &theme))
            })
            .when(
                panel.commits_from_base || panel.snapshot.is_some() || panel.snapshot_loading,
                |section| section.child(self.render_git_commit_search_input(panel, cx)),
            )
            .child(
                div()
                    .id(if active {
                        "git-commit-search-results"
                    } else {
                        "git-panel-commits"
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                    .when(active, |viewport| {
                        viewport
                            .flex()
                            .flex_col()
                            .children(self.render_git_commit_search_rows(search, width, cx))
                    })
                    .when(!active, |viewport| {
                        viewport.child(self.render_git_panel_history(panel, width, cx))
                    }),
            )
            .child(scrollbar::edge_fade(
                scroll.clone(),
                scrollbar::FadeEdge::Bottom,
                theme.surface,
            ))
            .child(scrollbar::vertical(&scroll, &scrollbar_state))
            .into_any_element()
    }

    /// The paged commit list. Rows mark commits the upstream lacks and dwell
    /// for their full message; a click opens the commit overview.
    fn render_git_panel_history(
        &self,
        panel: &GitPanelState,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let ahead = panel
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.upstream.as_ref())
            .map(|upstream| upstream.ahead)
            .unwrap_or(0);
        let mut rows = div().w_full().flex().flex_col().py(px(4.0));
        if let Some(upstream) = panel
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.upstream.as_ref())
        {
            rows = rows.child(self.render_git_panel_upstream_section(upstream, width, cx));
        }
        let merge_base_index = panel
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.merge_base.as_deref())
            .and_then(|merge_base| {
                panel
                    .commits
                    .iter()
                    .position(|entry| entry.sha == merge_base)
            });
        for (index, entry) in panel.commits.iter().enumerate() {
            // `git log` starts at HEAD and the first `ahead` entries are the
            // ones the upstream has not seen.
            let unpushed = !panel.commits_from_base && index < ahead as usize;
            let lane = if panel.commits_from_base {
                if index == 0 {
                    CommitLane::BaseHead
                } else {
                    CommitLane::Base
                }
            } else {
                match merge_base_index {
                    Some(0) if index == 0 => CommitLane::BaseHead,
                    Some(base_index) if index > base_index => CommitLane::Base,
                    Some(base_index) if index == base_index && index > 0 => CommitLane::FirstBase,
                    _ if index == 0 => CommitLane::Head,
                    _ => CommitLane::Worktree,
                }
            };
            rows = rows.child(self.render_git_panel_commit_row(
                entry,
                index,
                unpushed,
                Some(lane),
                width,
                "git-panel-commit",
                cx,
            ));
        }
        if panel.commits_loading {
            rows = rows.child(
                div()
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(motion::spin(icon(
                        "icons/loader-circle.svg",
                        12.0,
                        theme.text_tertiary,
                    ))),
            );
        } else if panel.commits.is_empty() {
            rows = rows.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(sp(12.0))
                    .text_color(theme.text_tertiary)
                    .child(tr!("git_panel.no_commits")),
            );
        } else if !panel.commits_exhausted {
            // Also reachable without scrolling on tall displays and after a failed page.
            let focus = self.transcript_control_focus("git-panel-more-commits", cx);
            rows = rows.child(
                div()
                    .id("git-panel-more-commits")
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .text_size(sp(12.0))
                    .text_color(theme.text_secondary)
                    .hover(|style| style.bg(theme.overlay_strong))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(tr!("git_panel.load_older"))
                    .on_activation(cx, |this, _, cx| this.load_more_git_panel_commits(cx)),
            );
        }
        rows
    }

    fn render_git_panel_commit_row(
        &self,
        entry: &CommitEntry,
        index: usize,
        unpushed: bool,
        lane: Option<CommitLane>,
        width: f32,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let focus = self.transcript_control_focus(format!("git-panel-commit-{}", entry.sha), cx);
        let popover = self
            .git_panel_commit_hover
            .as_ref()
            .is_some_and(|hover| hover.sha == entry.sha && hover.open)
            .then(|| {
                let preview = self
                    .git_panel
                    .as_ref()
                    .and_then(|panel| panel.commit_previews.get(&entry.sha))
                    .unwrap_or(entry);
                self.render_git_panel_commit_popover(preview, width, focus.clone(), cx)
            });
        let sha = entry.sha.clone();
        let entry_for_click = entry.clone();
        div()
            .id(SharedString::from(format!("{id_prefix}-{index}")))
            .debug_selector(|| format!("{id_prefix}-{index}"))
            .relative()
            .track_focus(&focus)
            .tab_index(0)
            .h(px(GIT_PANEL_COMMIT_ROW_HEIGHT))
            .pl(px(10.0))
            .pr(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_default()
            .ui_text(TextRole::RowTitle)
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .when(
                self.git_panel_commit_diff
                    .as_ref()
                    .is_some_and(|modal| modal.sha == entry.sha),
                |row| row.bg(theme.overlay_strong),
            )
            .when_some(lane, |row, lane| row.child(commit_graph_cell(lane, &theme)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme.text_secondary)
                    .child(entry.subject.clone()),
            )
            .when(unpushed, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-unpushed-{index}")))
                        .flex_none()
                        .tooltip(Tooltip::text(tr!("git_panel.unpushed")))
                        .child(icon("icons/arrow-up.svg", 10.0, theme.accent)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .ui_text(TextRole::Detail)
                    .text_color(theme.text_tertiary)
                    .child(format_time_ago(
                        unix_time().saturating_sub(entry.authored_at),
                    )),
            )
            .key_context(COMMIT_ROW_CONTEXT)
            .on_action({
                let hash = entry.sha.clone();
                move |_: &crate::input::Copy, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(hash.clone()));
                    cx.stop_propagation();
                }
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                this.git_panel_commit_row_hovered(sha.clone(), lane.map(|_| index), *hovered, cx);
            }))
            .on_activation(cx, move |this, window, cx| {
                this.open_git_panel_commit_diff(&entry_for_click, window, cx);
            })
            .children(popover)
    }

    fn render_git_panel_commit_popover(
        &self,
        entry: &CommitEntry,
        panel_width: f32,
        row_focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let hash = entry.sha.clone();
        let copy = div()
            .id("git-panel-copy-commit-hash")
            .debug_selector(|| "git-panel-copy-commit-hash".into())
            .track_focus(&self.transcript_control_focus("git-panel-copy-commit-hash", cx))
            .tab_index(0)
            .flex_none()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(4.0))
            .bg(theme.overlay)
            .text_color(theme.text)
            .font_family(crate::fonts::current(cx).code)
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay_strong))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(tr!("git_panel.copy_commit_hash")))
            .child(entry.short_sha.clone())
            .on_activation(cx, move |this, window, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(hash.clone()));
                if this
                    .git_panel
                    .as_ref()
                    .is_some_and(|panel| panel.commit_search.active())
                {
                    this.focus_git_commit_search(window, cx);
                } else {
                    window.focus(&row_focus, cx);
                }
            });
        let sha = entry.sha.clone();
        let card = div()
            .id("git-panel-commit-preview")
            .debug_selector(|| "git-panel-commit-preview".into())
            .w(px(panel_width.clamp(280.0, 400.0)))
            .occlude()
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                if let Some(hover) = this
                    .git_panel_commit_hover
                    .as_mut()
                    .filter(|hover| hover.sha == sha)
                {
                    hover.card_hovered = *hovered;
                    this.update_git_commit_hover(cx);
                }
            }))
            .child(git_panel_commit_card(
                entry,
                &theme,
                Some(copy.into_any_element()),
            ));
        deferred(FloatingSurface::anchored_beside_parent(
            card.into_any_element(),
            px(0.0),
            px(8.0),
        ))
        .into_any_element()
    }

    /// The panel's modals, drawn above the workspace.
    pub(super) fn render_git_panel_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // An open modal holds focus so Escape reaches its context no matter
        // where the pointer was last; the scrim keeps the panel unclickable
        // in the meantime. Once focus is anywhere inside the card — a button
        // tabbed to it — leave it alone instead of re-grabbing each frame.
        if self.git_panel_sync_conflict.is_some()
            || self.git_panel_unstaged_prompt
            || self.git_panel_land_prompt.is_some()
            || self.git_panel_discard_prompt.is_some()
        {
            let modal_focus = &self.git_panel_modal_focus;
            if !modal_focus.contains_focused(window, cx) {
                window.focus(modal_focus, cx);
            }
        }
        let mut overlays = Vec::new();
        overlays.extend(self.render_git_panel_unstaged_modal(window, cx));
        overlays.extend(self.render_git_panel_land_modal(window, cx));
        overlays.extend(self.render_git_panel_discard_modal(window, cx));
        overlays.extend(self.render_git_panel_conflict_modal(window, cx));
        overlays
    }

    fn git_panel_modal_layer(
        &self,
        id: &'static str,
        card: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let scrim = if theme.is_dark {
            gpui::hsla(0.0, 0.0, 0.0, 0.34)
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.16)
        };
        deferred(
            div()
                .id(id)
                .absolute()
                .inset_0()
                .occlude()
                .child(motion::scrim_enter(
                    SharedString::from(format!("{id}-scrim-enter")),
                    scrim,
                ))
                .p(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.dismiss_git_panel_modal(cx)),
                )
                .child(motion::modal_enter(
                    SharedString::from(format!("{id}-card-enter")),
                    card,
                )),
        )
        .with_priority(4)
        .into_any_element()
    }

    /// Enter on the modal card runs its primary action — Commit all for the
    /// nothing-staged prompt, Land for the land prompt, Resolve in chat for
    /// the conflicted sync — the same primary the archive dialog's bare
    /// Enter confirms. The commit-diff modal has no primary, so Enter there
    /// is a no-op.
    fn confirm_git_panel_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_panel_commit_diff.is_some() {
            return;
        }
        if self.git_panel_sync_conflict.is_some() {
            self.git_panel_resolve_in_chat(window, cx);
        } else if self.git_panel_unstaged_prompt {
            self.git_panel_unstaged_prompt = false;
            self.run_git_panel_commit(true, cx);
        } else if self.git_panel_land_prompt.take().is_some() {
            self.land_git_panel_workspace(PullStrategy::Rebase, cx);
            cx.notify();
        }
    }

    fn dismiss_git_panel_modal(&mut self, cx: &mut Context<Self>) {
        if self.git_panel_commit_diff.is_some() {
            self.git_panel_commit_diff = None;
        } else if self.git_panel_sync_conflict.is_some() {
            self.git_panel_sync_conflict = None;
        } else if self.git_panel_unstaged_prompt {
            self.git_panel_unstaged_prompt = false;
        } else if self.git_panel_land_prompt.is_some() {
            self.git_panel_land_prompt = None;
        } else if self.git_panel_discard_prompt.is_some() {
            self.git_panel_discard_prompt = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// "Nothing staged": Commit staged-only by default means a clean index
    /// needs an explicit choice before sweeping the whole worktree in.
    fn render_git_panel_unstaged_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.git_panel_unstaged_prompt {
            return None;
        }
        let theme = Theme::current(cx);
        let unstaged = self
            .git_panel
            .as_ref()
            .and_then(|panel| panel.snapshot.as_ref())
            .map(|snapshot| snapshot.unstaged.len())
            .unwrap_or(0);
        let confirm_label = if unstaged == 1 {
            tr!("git_panel.commit_all_one")
        } else {
            tr!("git_panel.commit_all", count = unstaged)
        };
        let confirm = modal_button(
            "git-panel-commit-all",
            confirm_label,
            true,
            &self.git_panel_unstaged_confirm_focus,
            theme,
            cx,
            |this, _, cx| {
                this.git_panel_unstaged_prompt = false;
                this.run_git_panel_commit(true, cx);
            },
        )
        .children(super::modal_shortcut::hint(
            &ConfirmGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let cancel = modal_button(
            "git-panel-commit-all-cancel",
            tr!("common.cancel"),
            false,
            &self.git_panel_unstaged_cancel_focus,
            theme,
            cx,
            |this, _, cx| {
                this.dismiss_git_panel_modal(cx);
            },
        )
        .children(super::modal_shortcut::hint(
            &DismissGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let card = self.git_panel_modal_card(true, cx).child(
            div()
                .px(px(16.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(sp(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(tr!("git_panel.nothing_staged")),
                )
                .child(
                    div()
                        .text_size(sp(12.5))
                        .line_height(sp(17.0))
                        .text_color(theme.text_secondary)
                        .child(tr!("git_panel.nothing_staged_description")),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(cancel)
                        .child(confirm),
                ),
        );
        Some(self.git_panel_modal_layer("git-panel-unstaged-modal", card, cx))
    }

    /// "Land onto <base>": the button's click armed this prompt because the
    /// run rewrites more than the worktree — it rebases, then fast-forwards
    /// the base branch itself.
    fn render_git_panel_land_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.git_panel_land_prompt.as_ref()?;
        let theme = Theme::current(cx);
        let description = if target.ahead == 1 {
            tr!(
                "git_panel.land_confirm_description_one",
                base = target.branch.clone()
            )
        } else {
            tr!(
                "git_panel.land_confirm_description",
                base = target.branch.clone(),
                count = target.ahead
            )
        };
        let confirm = modal_button(
            "git-panel-land-confirm",
            tr!("git_panel.land_onto", base = target.branch.clone()),
            true,
            &self.git_panel_land_confirm_focus,
            theme,
            cx,
            |this, _, cx| {
                this.git_panel_land_prompt = None;
                this.land_git_panel_workspace(PullStrategy::Rebase, cx);
            },
        )
        .children(super::modal_shortcut::hint(
            &ConfirmGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let cancel = modal_button(
            "git-panel-land-cancel",
            tr!("common.cancel"),
            false,
            &self.git_panel_land_cancel_focus,
            theme,
            cx,
            |this, _, cx| {
                this.dismiss_git_panel_modal(cx);
            },
        )
        .children(super::modal_shortcut::hint(
            &DismissGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let card = self.git_panel_modal_card(true, cx).child(
            div()
                .px(px(16.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(sp(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(tr!("git_panel.land_confirm_title")),
                )
                .child(
                    div()
                        .text_size(sp(12.5))
                        .line_height(sp(17.0))
                        .text_color(theme.text_secondary)
                        .child(description),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(cancel)
                        .child(confirm),
                ),
        );
        Some(self.git_panel_modal_layer("git-panel-land-modal", card, cx))
    }

    /// "Discard Changes": the one unrecoverable row action — a tracked path
    /// restores to HEAD, an untracked one is deleted outright, and the modal
    /// says which before it runs.
    fn render_git_panel_discard_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let discard = self.git_panel_discard_prompt.as_ref()?;
        let theme = Theme::current(cx);
        let (title, description, confirm_label) = if discard.untracked {
            (
                tr!("git_panel.discard_untracked_title"),
                tr!(
                    "git_panel.discard_untracked_description",
                    path = discard.path.clone()
                ),
                tr!("git_panel.discard_untracked_confirm"),
            )
        } else {
            (
                tr!("git_panel.discard_title"),
                tr!("git_panel.discard_description", path = discard.path.clone()),
                tr!("git_panel.discard_confirm"),
            )
        };
        let confirm = modal_button(
            "git-panel-discard-confirm",
            confirm_label,
            true,
            &self.git_panel_discard_confirm_focus,
            theme,
            cx,
            |this, _, cx| {
                if let Some(discard) = this.git_panel_discard_prompt.take() {
                    this.discard_git_panel_file(discard.path, cx);
                }
                cx.notify();
            },
        );
        let cancel = modal_button(
            "git-panel-discard-cancel",
            tr!("common.cancel"),
            false,
            &self.git_panel_discard_cancel_focus,
            theme,
            cx,
            |this, _, cx| {
                this.dismiss_git_panel_modal(cx);
            },
        )
        .children(super::modal_shortcut::hint(
            &DismissGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let card = self.git_panel_modal_card(false, cx).child(
            div()
                .px(px(16.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(sp(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(sp(12.5))
                        .line_height(sp(17.0))
                        .text_color(theme.text_secondary)
                        .child(description),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(cancel)
                        .child(confirm),
                ),
        );
        Some(self.git_panel_modal_layer("git-panel-discard-modal", card, cx))
    }

    /// The sync conflicted: Resolve in chat, Merge instead (rebase only), or
    /// abort back to where the checkout was.
    fn render_git_panel_conflict_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let conflict = self.git_panel_sync_conflict.as_ref()?;
        let theme = Theme::current(cx);
        let rebase = matches!(conflict.in_progress(), SyncInProgress::Rebase);
        let title = if rebase {
            tr!("git_panel.rebase_conflict")
        } else {
            tr!("git_panel.merge_conflict")
        };
        let abort_label = if rebase {
            tr!("git_panel.abort_rebase")
        } else {
            tr!("git_panel.abort_merge")
        };
        let description = match conflict {
            SyncConflict::Pull { .. } => tr!("git_panel.conflict_description"),
            SyncConflict::Land { base, .. } => {
                tr!("git_panel.land_conflict_description", base = base.clone())
            }
            SyncConflict::Rebase { base, .. } => {
                tr!(
                    "git_panel.rebase_onto_conflict_description",
                    base = base.clone()
                )
            }
        };
        let resolve = modal_button(
            "git-panel-resolve-in-chat",
            tr!("git_panel.resolve_in_chat"),
            true,
            &self.git_panel_conflict_resolve_focus,
            theme,
            cx,
            |this, window, cx| this.git_panel_resolve_in_chat(window, cx),
        )
        .children(super::modal_shortcut::hint(
            &ConfirmGitPanelModal,
            MODAL_CONTEXT,
            &theme,
            window,
            cx,
        ));
        let abort = modal_button(
            "git-panel-abort-sync",
            abort_label,
            false,
            &self.git_panel_conflict_abort_focus,
            theme,
            cx,
            |this, _, cx| this.git_panel_abort_sync(cx),
        );
        let mut buttons = div().flex().items_center().gap(px(6.0)).child(abort);
        if rebase {
            buttons = buttons.child(div().flex_1()).child(modal_button(
                "git-panel-merge-instead",
                tr!("git_panel.merge_instead"),
                false,
                &self.git_panel_conflict_merge_focus,
                theme,
                cx,
                |this, _, cx| this.git_panel_merge_instead(cx),
            ));
        } else {
            buttons = buttons.child(div().flex_1());
        }
        buttons = buttons.child(resolve);
        let mut content = div()
            .px(px(16.0))
            .py(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(sp(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(sp(12.5))
                    .line_height(sp(17.0))
                    .text_color(theme.text_secondary)
                    .child(description),
            );
        if !conflict.files().is_empty() {
            let code = crate::fonts::current(cx).code;
            // The conflict's own workspace, not the panel's — a SyncBase
            // conflict belongs to the base's checkout, which the open panel
            // may not show (or may not be open at all).
            let workspace = Some(conflict.workspace());
            let weak = cx.entity().downgrade();
            let mut files = div().flex().flex_col().py(px(2.0));
            for path in conflict.files() {
                let absolute = workspace
                    .as_ref()
                    .map(|workspace| workspace.join(path).to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                files = files.child(file_link(
                    div()
                        .id(SharedString::from(format!(
                            "git-panel-conflict-file-{path}"
                        )))
                        .px(px(8.0))
                        .py(px(2.0))
                        .w_full()
                        .truncate()
                        .text_size(sp(12.0))
                        .font_family(code.clone())
                        .text_color(theme.text_secondary)
                        .child(path.clone()),
                    &self.transcript_control_focus(format!("git-panel-conflict-file-{path}"), cx),
                    absolute,
                    self,
                    &weak,
                    format!("file-link-menu-conflict-file-{path}"),
                    cx,
                ));
            }
            let scroll = self.git_panel_conflict_files_scroll.clone();
            let wheel = scroll.clone();
            content = content.child(
                div()
                    .flex_none()
                    .max_h(px(160.0))
                    .flex()
                    .flex_col()
                    .relative()
                    .rounded(px(8.0))
                    .border(hairline())
                    .border_color(theme.border)
                    .child(
                        div()
                            .id("git-panel-conflict-files")
                            .max_h(px(160.0))
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                            .child(files),
                    )
                    .child(scrollbar::vertical(
                        &scroll,
                        &self.git_panel_conflict_files_scrollbar,
                    )),
            );
        }
        let card = self.git_panel_modal_card(true, cx).child(content.child(buttons));
        Some(self.git_panel_modal_layer("git-panel-conflict-modal", card, cx))
    }

    fn git_panel_modal_card(
        &self,
        confirm_on_shortcut: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        div()
            .id("git-panel-modal-card")
            .track_focus(&self.git_panel_modal_focus)
            .tab_index(0)
            .key_context(MODAL_CONTEXT)
            .tab_group()
            .when(confirm_on_shortcut, |card| {
                card.on_action(cx.listener(|this, _: &ConfirmGitPanelModal, window, cx| {
                    this.confirm_git_panel_modal(window, cx);
                }))
            })
            .on_action(cx.listener(|this, _: &DismissGitPanelModal, _, cx| {
                this.dismiss_git_panel_modal(cx);
            }))
            .w(px(420.0))
            .overflow_hidden()
            .rounded(px(16.0))
            .border(hairline())
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    pub(super) fn render_git_panel_commit_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(modal) = self.git_panel_commit_diff.as_ref() else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        // `…/commit/<sha>` and `#<n>` issue links only make sense when the
        // workspace's origin remote is a github.com repository.
        let github_base = self
            .git_panel_origin()
            .and_then(branches::github_remote_base);
        let (subject_text, subject_linked) = linkified_commit_text(
            "git-panel-commit-modal-subject-text",
            &modal.subject,
            github_base.as_deref(),
            theme.accent,
        );
        let body = match &modal.state {
            GitPanelCommitDiffState::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(motion::spin(icon(
                    "icons/loader-circle.svg",
                    14.0,
                    theme.text_tertiary,
                )))
                .into_any_element(),
            GitPanelCommitDiffState::Failed(error) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .text_size(sp(12.5))
                .text_color(theme.danger)
                .child(error.clone())
                .into_any_element(),
            GitPanelCommitDiffState::Ready(snapshot) => {
                if snapshot.files.is_empty() {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(sp(12.5))
                        .text_color(theme.text_tertiary)
                        .child(tr!("diff.no_changes"))
                        .into_any_element()
                } else {
                    let entity = cx.entity().downgrade();
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(
                            list(modal.list_state.clone(), move |index, _window, cx| {
                                entity
                                    .upgrade()
                                    .map(|entity| {
                                        entity.update(cx, |this, cx| {
                                            let line_index = this
                                                .git_panel_commit_diff
                                                .as_ref()
                                                .and_then(|modal| {
                                                    modal.visible_line_indexes.get(index)
                                                })
                                                .copied();
                                            line_index.map_or_else(
                                                || div().into_any_element(),
                                                |line_index| {
                                                    this.render_git_panel_commit_diff_line(
                                                        line_index, cx,
                                                    )
                                                },
                                            )
                                        })
                                    })
                                    .unwrap_or_else(|| div().into_any_element())
                            })
                            .size_full(),
                        )
                        .child(scrollbar::vertical(&modal.list_state, &modal.scrollbar))
                        .into_any_element()
                }
            }
        };
        let header = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            // The hash and subject share one baseline so different
            // faces and sizes still sit on the same line; the buttons
            // stay centered on the row itself.
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_none()
                            .font_family(crate::fonts::current(cx).code)
                            .text_size(sp(12.0))
                            .text_color(theme.text_tertiary)
                            .child(modal.sha.chars().take(8).collect::<String>()),
                    )
                    .child(
                        div()
                            .id("git-panel-commit-modal-subject")
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .when(!subject_linked, |element| {
                                element.tooltip(Tooltip::text(modal.subject.clone()))
                            })
                            .child(subject_text),
                    ),
            )
            .when(
                matches!(&modal.state, GitPanelCommitDiffState::Ready(_)),
                |row| {
                    let all_collapsed = modal.state.snapshot().is_some_and(|snapshot| {
                        !snapshot.files.is_empty()
                            && modal.collapsed_files.len() == snapshot.files.len()
                    });
                    row.child(
                        div()
                            .id("git-panel-commit-modal-toggle-all")
                            .track_focus(
                                &self.transcript_control_focus("git-panel-commit-toggle-all", cx),
                            )
                            .tab_index(0)
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .text_size(sp(11.5))
                            .text_color(theme.text_secondary)
                            .hover(|style| style.bg(theme.overlay))
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .child(if all_collapsed {
                                tr!("diff.expand_all_files")
                            } else {
                                tr!("diff.collapse_all_files")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_git_panel_commit_files(None, cx)
                            }))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.toggle_git_panel_commit_files(None, cx);
                                    cx.stop_propagation();
                                }
                            })),
                    )
                },
            )
            .when_some(github_base.clone(), |row, base| {
                let url = format!("{base}/commit/{}", modal.sha);
                row.child(
                    icon_button("git-panel-commit-modal-github", "icons/github.svg", theme)
                        .track_focus(
                            &self.transcript_control_focus("git-commit-overview-github", cx),
                        )
                        .tab_index(0)
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .tooltip(Tooltip::text(tr!("git_panel.view_on_github")))
                        .on_activation_app(move |_, cx| cx.open_url(&url)),
                )
            })
            .child(
                icon_button("git-panel-commit-modal-close", "icons/x.svg", theme)
                    .track_focus(&self.transcript_control_focus("git-commit-overview-close", cx))
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .tooltip(Tooltip::text(tr!("common.close")))
                    .on_activation(cx, Self::close_git_commit_overview),
            )
            .when(!self.right_panel_slot_visible(), |header| {
                header.child(self.render_panel_toggles(cx))
            });
        div()
            .id("git-panel-commit-view")
            .debug_selector(|| "git-panel-commit-view".into())
            .track_focus(&self.git_commit_overview_focus(cx))
            .key_context(COMMIT_OVERVIEW_CONTEXT)
            .on_action(
                cx.listener(|this, _: &PreviousCommitSearchResult, window, cx| {
                    this.navigate_git_commit(-1, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &NextCommitSearchResult, window, cx| {
                this.navigate_git_commit(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissGitPanelModal, window, cx| {
                this.close_git_commit_overview(window, cx);
            }))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.canvas)
            .child(
                div()
                    .border_b(hairline())
                    .border_color(theme.separator)
                    .child(self.render_header_frame(header.into_any_element(), window, cx)),
            )
            .when(!modal.body.is_empty(), |card| {
                let scroll = modal.body_scroll.clone();
                let wheel = scroll.clone();
                let (body_text, _) = linkified_commit_text(
                    "git-panel-commit-modal-body-text",
                    &commit_body_text(&modal.body),
                    github_base.as_deref(),
                    theme.accent,
                );
                card.child(
                    div()
                        .flex_none()
                        .relative()
                        .max_h(px(84.0))
                        .border_b(hairline())
                        .border_color(theme.separator)
                        .child(
                            div()
                                .id("git-panel-commit-modal-body")
                                .w_full()
                                .max_h(px(84.0))
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .on_scroll(move |_, _, cx| contain_scroll(&wheel, cx))
                                .child(
                                    div()
                                        .px(px(14.0))
                                        .py(px(8.0))
                                        .text_size(sp(12.5))
                                        .line_height(sp(17.0))
                                        .text_color(theme.text_secondary)
                                        .child(body_text),
                                ),
                        )
                        .child(scrollbar::vertical(&scroll, &modal.body_scrollbar)),
                )
            })
            .child(body)
            .into_any_element()
    }

    pub(super) fn close_git_commit_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_git_panel_modal(cx);
        if (self.git_panel_visible || self.git_tab_visible())
            && self
                .git_panel
                .as_ref()
                .is_some_and(|panel| panel.commit_search.active())
            && self.focus_git_commit_search(window, cx)
        {
            return;
        }
        if self.git_panel_visible {
            window.focus(&self.right_panel_focus, cx);
        } else if self.git_tab_visible() {
            window.focus(&self.git_tab_focus(cx), cx);
        } else {
            self.focus_after_git_panel(window, cx);
        }
    }

    /// A row in the commit-diff modal — the Review panel's own row shapes,
    /// minus the expand affordances.
    fn render_git_panel_commit_diff_line(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(modal) = self.git_panel_commit_diff.as_ref() else {
            return div().into_any_element();
        };
        let GitPanelCommitDiffState::Ready(snapshot) = &modal.state else {
            return div().into_any_element();
        };
        let Some(line) = snapshot.lines.get(index) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let code_family = crate::fonts::current(cx).code;
        match &line.kind {
            crate::review_diff::LineKind::FileHeader => {
                let Some(file) = snapshot.files.get(line.file_index) else {
                    return div().into_any_element();
                };
                let open_path = file.path.clone();
                let file_index = line.file_index;
                let collapsed = modal.collapsed_files.contains(&file_index);
                let focus = self.transcript_control_focus(
                    format!("git-panel-commit-file-toggle-{file_index}"),
                    cx,
                );
                div()
                    .id(SharedString::from(format!(
                        "git-panel-commit-file-header-{file_index}"
                    )))
                    .track_focus(&focus)
                    .tab_index(0)
                    .w_full()
                    .min_w_0()
                    .h(px(26.0))
                    .pl(px(12.0))
                    .pr(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .bg(theme.overlay)
                    .border_b(hairline())
                    .border_color(theme.separator)
                    .child(file_icon(right_panel::file_icon_for_path(&file.path), 13.0))
                    .child(icon(
                        if collapsed {
                            "icons/chevron-right.svg"
                        } else {
                            "icons/chevron-down.svg"
                        },
                        10.0,
                        theme.text_ghost,
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "git-panel-commit-modal-file-{}",
                                line.file_index
                            )))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .tooltip(Tooltip::text(file.path.clone()))
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(12.0))
                            .text_color(theme.success)
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(12.0))
                            .text_color(theme.danger)
                            .child(format!("-{}", file.deletions)),
                    )
                    .when(!self.previewing_git_base(), |row| {
                        row.child(
                            icon_button(
                                SharedString::from(format!(
                                    "git-panel-commit-modal-open-{}",
                                    line.file_index
                                )),
                                "icons/external-link.svg",
                                theme,
                            )
                            .tooltip(Tooltip::text(self.open_commit_file_tooltip()))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_commit_file(&open_path, None, cx);
                                    cx.stop_propagation();
                                },
                            )),
                        )
                    })
                    .hover(|style| style.bg(theme.overlay_strong))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_git_panel_commit_files(Some(file_index), cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_git_panel_commit_files(Some(file_index), cx);
                            cx.stop_propagation();
                        }
                    }))
                    .into_any_element()
            }
            crate::review_diff::LineKind::Gap(gap) => transcript_view::activity_diff_break_row(
                Some(tr!("diff.unmodified_lines", count = gap.count())),
                code_family,
                &theme,
            ),
            crate::review_diff::LineKind::HunkHeader | crate::review_diff::LineKind::Meta => {
                transcript_view::activity_diff_break_row(
                    (!line.content.is_empty()).then(|| line.content.clone()),
                    code_family,
                    &theme,
                )
            }
            crate::review_diff::LineKind::Context
            | crate::review_diff::LineKind::Addition
            | crate::review_diff::LineKind::Deletion => {
                let row = right_panel::render_diff_code_row(
                    line,
                    index,
                    "git-panel-commit-diff",
                    &self.transcript_selection,
                    right_panel::DiffRowStyle::activity(self.state.code_font_size, code_family),
                    &theme,
                );
                let Some(file) = snapshot.files.get(line.file_index) else {
                    return row;
                };
                if self.previewing_git_base() {
                    return row;
                }
                // A double-click opens the file at the row's shown line —
                // the postimage number, falling back to the preimage for
                // deletions.
                let path = file.path.clone();
                let target_line = line.new_line.or(line.old_line);
                div()
                    .id(SharedString::from(format!(
                        "git-panel-commit-diff-open-{index}"
                    )))
                    .w_full()
                    .child(row)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 2 {
                            this.open_commit_file(&path, target_line, cx);
                        }
                    }))
                    .into_any_element()
            }
        }
    }
}

/// The author's avatar image: their GitHub picture when the commit used
/// GitHub's `noreply` alias (`<id>+<user>@users.noreply.github.com` or the
/// bare `<user>@` form), the Gravatar for the address otherwise. `None` for
/// a missing email — the byline then reads as before.
fn commit_author_avatar(email: &str) -> Option<SharedString> {
    let email = email.trim();
    if email.is_empty() {
        return None;
    }
    let lower = email.to_ascii_lowercase();
    if let Some(local) = lower.strip_suffix("@users.noreply.github.com") {
        // The id-prefixed form carries the login after the `+`.
        let username = local.rsplit('+').next().unwrap_or_default();
        if !username.is_empty() {
            return Some(format!("https://github.com/{username}.png?size=64").into());
        }
    }
    let digest = format!("{:x}", <md5::Md5 as md5::Digest>::digest(lower));
    Some(format!("https://www.gravatar.com/avatar/{digest}?s=64&d=identicon").into())
}

/// Whether a log entry is the commit `sha` names — full or abbreviated —
/// without asking Git.
fn commit_entry_matches(entry: &CommitEntry, sha: &str) -> bool {
    let sha = sha.to_ascii_lowercase();
    !sha.is_empty() && entry.sha.to_ascii_lowercase().starts_with(&sha)
}

/// The transcript commit reference containing `position`, consulting this
/// frame's painted geometry. `resolved_only` restricts hits to SHAs already
/// confirmed against the workspace — clicks and hovers need it; the pointer's
/// prefetch path takes the wider candidate set so pointing at an unverified
/// hex run kicks off its lookup.
fn transcript_commit_hit_in(
    selection: &TranscriptSelection,
    position: Point<Pixels>,
    resolved_only: bool,
) -> Option<TranscriptCommitHit> {
    let registry = selection.registry.borrow();
    let resolved = selection.resolved_commits.borrow();
    for entry in registry.entries() {
        if entry.commit_refs.is_empty() || entry.geometry.is_missing() {
            continue;
        }
        for (range, sha) in &entry.commit_refs {
            // Candidates a lookup hasn't confirmed are plain text — no hover,
            // no press.
            if resolved_only && !resolved.contains(sha.as_str()) {
                continue;
            }
            let hit = crate::md::render::text_range_bounds(&entry.geometry, range)
                .iter()
                .any(|rect| rect.contains(&position));
            if hit {
                return Some(TranscriptCommitHit {
                    key: entry.key.clone(),
                    range: range.clone(),
                    sha: sha.clone(),
                });
            }
        }
    }
    None
}

/// The confirmed commit reference under `position` — the interactive set.
pub(super) fn transcript_commit_hit_at(
    selection: &TranscriptSelection,
    position: Point<Pixels>,
) -> Option<TranscriptCommitHit> {
    transcript_commit_hit_in(selection, position, true)
}

/// The commit *candidate* under `position`, verified or not — used to start a
/// lookup for text the pointer already rests on.
pub(super) fn transcript_commit_candidate_at(
    selection: &TranscriptSelection,
    position: Point<Pixels>,
) -> Option<TranscriptCommitHit> {
    transcript_commit_hit_in(selection, position, false)
}

/// The commit card shared by the Git panel row tooltip and transcript SHA
/// popover: full subject, clamped body, author/time, and `+/-` totals.
fn git_panel_commit_card(
    entry: &CommitEntry,
    theme: &Theme,
    copy_button: Option<AnyElement>,
) -> AnyElement {
    let body = commit_body_text(&entry.body);
    let ago = format_time_ago(unix_time().saturating_sub(entry.authored_at));
    let byline = if entry.author.is_empty() {
        ago
    } else {
        format!("{} · {}", entry.author, ago)
    };
    let mut meta = div()
        .flex_none()
        .px(px(12.0))
        .py(px(5.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .border_t(hairline())
        .border_color(theme.separator)
        .text_size(sp(11.0))
        .text_color(theme.text_tertiary)
        .when_some(commit_author_avatar(&entry.author_email), |meta, source| {
            meta.child(
                img(source)
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_none()
                    .rounded(px(4.0)),
            )
        })
        .child(div().min_w_0().flex_1().truncate().child(byline));
    if entry.additions + entry.deletions > 0 {
        meta = meta
            .child(
                div()
                    .flex_none()
                    .text_color(theme.success)
                    .child(format!("+{}", entry.additions)),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.danger)
                    .child(format!("-{}", entry.deletions)),
            );
    }
    div()
        .id("git-panel-commit-message-card")
        // The card floats over neighboring text; don't let clicks land under it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .overflow_hidden()
        .rounded(px(10.0))
        .border(hairline())
        .border_color(theme.border)
        .bg(theme.raised)
        .shadow_lg()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px(px(12.0))
                .pt(px(8.0))
                .pb(px(6.0))
                .text_size(sp(12.5))
                .line_height(sp(16.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(entry.subject.clone()),
        )
        .when(!body.is_empty(), |card| {
            card.child(
                div()
                    .flex_none()
                    .px(px(12.0))
                    .pb(px(8.0))
                    .text_size(sp(12.0))
                    .line_height(sp(16.0))
                    .text_color(theme.text_secondary)
                    .line_clamp(4)
                    .text_ellipsis()
                    .child(body),
            )
        })
        .child(meta.children(copy_button))
        .into_any_element()
}

/// `#<number>` issue/PR references in commit text. A `#` qualifies with a
/// non-word (or start) edge on its left and the digits with a non-word (or
/// end) edge on their right, so `x#5` and `#5x` stay literal.
fn issue_ref_spans(text: &str) -> Vec<(Range<usize>, u64)> {
    fn word_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'#' || (index > 0 && word_byte(bytes[index - 1])) {
            index += 1;
            continue;
        }
        let digits = index + 1;
        let mut end = digits;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == digits || (end < bytes.len() && word_byte(bytes[end])) {
            index += 1;
            continue;
        }
        if let Ok(number) = text[digits..end].parse::<u64>() {
            spans.push((index..end, number));
        }
        index = end;
    }
    spans
}

/// `text` with each `#<n>` span linked to `<base>/issues/<n>` — GitHub
/// forwards the issue URL to the pull request when the number names one.
/// The second return says whether anything linked, so a caller can drop its
/// plain-text tooltip instead of stacking it under the link's URL hint.
fn linkified_commit_text(
    id: impl Into<ElementId>,
    text: &str,
    base: Option<&str>,
    link_color: Hsla,
) -> (AnyElement, bool) {
    let Some(base) = base else {
        return (text.to_owned().into_any_element(), false);
    };
    let spans = issue_ref_spans(text);
    if spans.is_empty() {
        return (text.to_owned().into_any_element(), false);
    }
    let styled =
        StyledText::new(text.to_owned()).with_highlights(spans.iter().map(|(range, _)| {
            (
                range.clone(),
                HighlightStyle {
                    color: Some(link_color),
                    underline: Some(UnderlineStyle {
                        color: Some(link_color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )
        }));
    let (ranges, urls): (Vec<Range<usize>>, Vec<String>) = spans
        .into_iter()
        .map(|(range, number)| (range, format!("{base}/issues/{number}")))
        .unzip();
    let tooltip_urls = urls.clone();
    (
        InteractiveText::new(id, styled)
            .on_click(ranges, move |clicked, _, cx| {
                if let Some(url) = urls.get(clicked) {
                    cx.open_url(url);
                }
            })
            .tooltip(move |clicked, window, cx| {
                tooltip_urls
                    .get(clicked)
                    .map(|url| Tooltip::text(url.clone())(window, cx))
            })
            .into_any_element(),
        true,
    )
}

/// A commit body reads like Markdown source: single newlines are soft breaks
/// and collapse to spaces, while blank lines still separate paragraphs.
fn commit_body_text(body: &str) -> String {
    body.split("\n\n")
        .map(|paragraph| paragraph.lines().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The file-diff card's floating surface. The trailing spacer makes the
/// surface measure `panel - overlap` wider than the
/// card; right-aligning then parks the card's right edge just inside the
/// panel's left edge — the "barely overlaps" placement.
fn git_panel_hover_card(card: Stateful<Div>, panel_width: f32, window: &Window) -> AnyElement {
    let card_width = GIT_PANEL_DIFF_WIDTH
        .min((f32::from(window.viewport_size().width) - panel_width - 24.0).max(240.0));
    let spacer = (panel_width - GIT_PANEL_DIFF_OVERLAP).max(0.0);
    deferred(FloatingSurface::anchored_to_parent(
        div()
            .w(px(card_width + spacer))
            .h_auto()
            .flex()
            .child(card.w(px(card_width)).flex_none())
            .child(div().flex_1())
            .into_any_element(),
        MenuAlign::AboveRight,
        px(-GIT_PANEL_DIFF_OVERLAP),
        px(12.0),
    ))
    .into_any_element()
}

fn modal_button(
    id: &'static str,
    label: String,
    primary: bool,
    focus: &FocusHandle,
    theme: Theme,
    cx: &mut Context<Waku>,
    activate: impl Fn(&mut Waku, &mut Window, &mut Context<Waku>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(focus)
        .tab_index(0)
        .h(px(28.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .border(hairline())
        .border_color(theme.border.opacity(0.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .justify_center()
        .cursor_default()
        .text_size(sp(12.5))
        .font_weight(if primary {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if primary {
            theme.text
        } else {
            theme.text_secondary
        })
        .bg(if primary {
            theme.overlay_strong
        } else {
            theme.overlay
        })
        .hover(|style| style.bg(theme.selection))
        .active(|style| style.opacity(0.8))
        .focus_visible(|style| style.bg(theme.focus_highlight()))
        .child(label)
        .on_activation(cx, activate)
}

fn reference_sha(reference: &str) -> String {
    crate::model::ReferenceContext::decode_reference(reference)
        .map_or_else(|| reference.to_owned(), |(_, sha)| sha)
}
