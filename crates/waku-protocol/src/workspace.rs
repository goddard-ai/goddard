use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::composer::{FileEntry, SlashCommand};
use crate::git::{
    AgentInvocation, ArchivePreview, BasePushState, BranchMetadata, BranchSnapshot,
    BranchUpstreamSnapshot, CheckoutStatus, CommitEntry, CommitSnapshot, CreatedWorktree,
    GitPanelSnapshot, LandOutcome, PullOutcome, PullStrategy, PushBaseOutcome, RebaseOutcome,
    RemoteFileRef, ReviewQueue,
};
use crate::model::{Checkpoint, ProviderKind};

/// The refs whose reachable commits are included in a search.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CommitSearchScope {
    Head,
    Base { branch: Option<String> },
    AllRefs,
    File { path: String },
}

/// Confirmed commands for a project's local QA sessions.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QaConfig {
    #[serde(default)]
    pub ready_branch: String,
    #[serde(default)]
    pub open_targets: String,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub server_url: String,
    pub dev_command: String,
    pub install_command: String,
    pub branch: String,
}

/// Immutable identity of the checkout the human is testing.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QaCheckout {
    #[serde(default)]
    pub session_id: Option<Uuid>,
    /// Recovery only for an interrupted session that borrowed the primary checkout.
    #[serde(default)]
    pub original_head: Option<String>,
    #[serde(default)]
    pub original_branch: Option<String>,
    pub base_branch: String,
    pub base_sha: String,
    pub qa_branch: String,
    pub commit: crate::git::CommitEntry,
    pub worktree: crate::git::CreatedWorktree,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReviewDiffSource {
    LastTurn {
        session_id: Uuid,
        turn_id: Uuid,
        turn_count: usize,
    },
    Uncommitted,
    Unstaged,
    Staged,
    Committed,
    Branch,
    /// Marks a `CommitDiff` result's data; `CollectReviewDiff` never receives
    /// it because a commit diff comes from `git show`, not a range diff.
    Commit,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDiffData {
    pub source: ReviewDiffSource,
    pub numstat: String,
    pub patch: String,
    pub complete_context: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkingTreeEntry {
    pub relative_path: String,
    #[ts(type = "string")]
    pub absolute_path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub expanded: bool,
    pub depth: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestState {
    Open,
    Closed,
    Merged,
}

/// Where a pull request's reviews stand, as the host summarises them. The
/// field itself is optional because some hosts report no rollup; absent means
/// the host did not say, not that a review is outstanding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// A pull request's checks rolled up to one signal: any failure reports
/// `Failing`, otherwise any unfinished check reports `Pending`. Absent means
/// the host reported no checks at all, which renders as nothing rather than
/// as passing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestCheckStatus {
    Passing,
    Pending,
    Failing,
}

/// One pull request as the sidebar badge reads it. Fields past `is_draft` are
/// optional because a host read may omit them; absent renders as unknown, not
/// as a neutral value. Timestamps are unix seconds, matching session and turn
/// times.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PullRequestState,
    pub is_draft: bool,
    pub base_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<PullRequestReviewDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_status: Option<PullRequestCheckStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
    /// Author login, when the read that produced this row asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Head branch name, when the read that produced this row asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
}

/// A GitHub repository as `gh` resolves it for a working directory. `host` is
/// `None` for github.com and names the GitHub Enterprise host otherwise.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRepoRef {
    pub owner: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub web_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
}

/// Why a repo's GitHub reads cannot be answered. `Ready` pairs with a
/// resolved repo or confirms there is no GitHub remote. The other variants
/// tell the UI whether to install `gh`, authenticate, or retry an uncertain
/// lookup.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum GitHubAvailability {
    Ready,
    MissingCli,
    Unauthenticated,
    Unavailable,
}

/// Open/closed/all filter shared by issue and pull-request list reads.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum WorkItemQueryState {
    Open,
    Closed,
    All,
}

/// Issue or pull request — which `gh` noun a work-item operation addresses.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum WorkItemKind {
    Issue,
    PullRequest,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum IssueState {
    Open,
    Closed,
}

/// Why the host says an issue closed: `NotPlanned` renders as the muted
/// circle-slash rather than the done glyph. `Reopened` travels for
/// completeness — clients render it as open. Absent means the host did not
/// say, which reads as an ordinary close.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum IssueStateReason {
    Completed,
    NotPlanned,
    Reopened,
}

/// One issue as the GitHub browser's list reads it.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IssueSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: IssueState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<IssueStateReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<u64>,
}

/// One comment on an issue or pull request.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkItemComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
}

/// An issue with its body and comment thread.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IssueDetail {
    pub summary: IssueSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default)]
    pub comments: Vec<WorkItemComment>,
}

/// Which `.github/ISSUE_TEMPLATE` entry a picker row represents: a Markdown
/// template whose body prefills the form, a YAML form only github.com can
/// render, or a `config.yml` contact link that opens externally.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum IssueTemplateKind {
    Markdown,
    YamlForm,
    ContactLink,
}

/// One row in the new-issue template picker.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IssueTemplate {
    /// Frontmatter `name`, or the filename stem when absent.
    pub name: String,
    /// Frontmatter `about`/`description` — the picker's detail line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Frontmatter `title` — the title field's starting text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_prefix: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    /// The Markdown template's body minus its frontmatter.
    #[serde(default)]
    pub body: String,
    /// The file's name inside `.github/ISSUE_TEMPLATE` — the `?template=`
    /// parameter a YAML form's web fallback needs.
    pub filename: String,
    /// Contact links carry the URL they open; templates leave it `None` —
    /// theirs is built from the repo's web URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub kind: IssueTemplateKind,
}

/// The new-issue form's submission — empty `body`/`labels`/`assignees`
/// omit the corresponding `gh` flags.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateIssueInput {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    /// `gh` matches the milestone by exact title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
}

/// One file changed by a pull request.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
}

/// One commit on a pull request's head branch.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCommit {
    pub sha: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Unix seconds, matching the other work-item timestamps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored_at: Option<u64>,
}

/// One check run or commit status on a pull request's head. `run_id` is the
/// Actions run the check belongs to — what `gh run view` needs for its log —
/// recovered from the check's details URL.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheck {
    pub name: String,
    pub status: PullRequestCheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRelease {
    pub tag_name: String,
    pub name: String,
    pub is_draft: bool,
    pub is_prerelease: bool,
    pub published_at: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubReleaseAsset {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubWorkflowRun {
    pub database_id: u64,
    pub name: String,
    pub display_title: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub head_branch: Option<String>,
    pub created_at: Option<String>,
    pub attempt: u64,
    #[serde(default)]
    pub jobs: Vec<GitHubWorkflowJob>,
    #[serde(default)]
    pub failed_log: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubWorkflowJob {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    #[serde(default)]
    pub steps: Vec<GitHubWorkflowStep>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitHubWorkflowStep {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

/// An inline review comment on a pull request's diff — the
/// `pulls/<N>/comments` read `gh pr view --json` does not expose.
/// `line_label` is the human-facing range ("4", "4-9") resolved from the
/// comment's line fields.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
}

/// A pull request with its body, comment thread, checks, commits, and
/// changed files.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDetail {
    pub summary: PullRequestSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default)]
    pub comments: Vec<WorkItemComment>,
    #[serde(default)]
    pub review_comments: Vec<PullRequestReviewComment>,
    #[serde(default)]
    pub checks: Vec<PullRequestCheck>,
    #[serde(default)]
    pub commits: Vec<PullRequestCommit>,
    #[serde(default)]
    pub files: Vec<PullRequestFile>,
}

/// One linked worktree or the repository's ordinary checkout, enriched with
/// status for the Projects page's worktree table. `None` fields mean the
/// read could not answer rather than a neutral value.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RepoWorktree {
    /// Absolute worktree path.
    #[ts(type = "string")]
    pub path: PathBuf,
    /// HEAD commit sha.
    pub head: String,
    /// Checked-out branch short name; `None` for detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The repository's main (ordinary) working tree, never a linked one.
    pub is_main: bool,
    /// Tracked + untracked change count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty_files: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u64>,
    /// Unix seconds of HEAD's commit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_commit_at: Option<u64>,
}

/// One local branch or remote-tracking ref for the Projects page's branch
/// table. Remote entries carry `remote` ("origin") and `name` without the
/// remote prefix; local entries have `remote: None`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranch {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u64>,
    /// Unix seconds of the tip commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_commit_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_commit_subject: Option<String>,
    /// Worktree path currently holding this branch checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string")]
    pub checked_out_in: Option<PathBuf>,
}

/// One branch `DeleteBranches` could not remove, with Git's own wording.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BranchDeleteFailure {
    pub name: String,
    pub error: String,
}

/// The kind of GitHub subject a notification thread points at. `Other`
/// keeps forward compatibility with subject types this build does not map.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NotificationSubjectType {
    PullRequest,
    Issue,
    Discussion,
    Release,
    Commit,
    CheckSuite,
    WorkflowRun,
    RepositoryInvitation,
    RepositoryVulnerabilityAlert,
    Other,
}

/// Why GitHub raised the thread — drives the reason pill and which threads
/// may raise an OS banner.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NotificationReason {
    Assign,
    Author,
    CiActivity,
    Comment,
    Invitation,
    Manual,
    Mention,
    ReviewRequested,
    SecurityAlert,
    StateChange,
    Subscribed,
    TeamMention,
    Other,
}

/// One GitHub notification thread as the inbox lists it. `url` is the
/// already-resolved web address; `number` is the pull request or issue
/// number when the subject type carries one — together they let a client
/// deep-link without re-resolving the subject.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NotificationThread {
    /// GitHub's thread id, the mark-read/done handle.
    pub id: String,
    /// `owner/name` — the inbox's grouping key.
    pub repo: String,
    /// The repository's web URL, the fallback open target.
    pub repo_url: String,
    pub title: String,
    pub subject_type: NotificationSubjectType,
    pub reason: NotificationReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    pub unread: bool,
    /// Unix seconds, matching session and turn times.
    pub updated_at: u64,
}

/// One poll of the notifications endpoint. `Unchanged` means the
/// conditional request came back 304 — the client's threads still stand.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum NotificationPoll {
    /// `gh` is missing or unauthenticated — the same availability model the
    /// repo-level surfaces report.
    Unavailable { availability: GitHubAvailability },
    Unchanged {
        /// The endpoint's `X-Poll-Interval` advisory, when it sent one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        poll_interval_seconds: Option<u64>,
    },
    Changed {
        threads: Vec<NotificationThread>,
        /// The response's `ETag`, replayed as `If-None-Match` on the next
        /// poll — the validator github.com actually sends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        /// The response's `Last-Modified`, replayed as `If-Modified-Since`
        /// for hosts that send one instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_modified: Option<String>,
        /// The endpoint's `X-Poll-Interval` advisory, when it sent one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        poll_interval_seconds: Option<u64>,
    },
}

/// A directory of reproducible output — a dependency install or a build
/// artifact — a worktree can lose without losing work: getting it back
/// is an install or a rebuild. `path` is absolute on the daemon host;
/// `bytes` is its on-disk size when the scan ran.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReclaimablePath {
    #[ts(type = "string")]
    pub path: PathBuf,
    pub bytes: u64,
}

/// One path `ReclaimPaths` could not delete, carrying the OS error's own
/// wording.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReclaimFailure {
    #[ts(type = "string")]
    pub path: PathBuf,
    pub error: String,
}

/// Which file set `ListProjectFiles` enumerates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProjectFilesListing {
    /// The checkout on disk — tracked files plus unignored untracked ones.
    #[default]
    WorkingTree,
    /// The committed tree at `base_ref` — the file set a worktree created
    /// from that base would hold. `None` resolves the repository's default
    /// branch, the same base `CreateWorktree` picks.
    BaseRef { base_ref: Option<String> },
    /// The base-ref tree plus the named paths that are currently untracked in
    /// the checkout. Used by task file search to surface files linked in its
    /// transcript without listing every working-tree-only file.
    BaseRefWithUntracked {
        base_ref: Option<String>,
        paths: Vec<String>,
    },
}

impl ProjectFilesListing {
    /// `serde(skip_serializing_if)` helper: an absent field means the same
    /// thing to older peers.
    pub fn is_working_tree(&self) -> bool {
        matches!(self, Self::WorkingTree)
    }
}

/// A checkpoint belongs to one incarnation of a turn, never its reused number.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
pub struct TurnCheckpointIdentity {
    pub turn_id: Uuid,
    #[ts(type = "number")]
    pub history_generation: u64,
}

impl TurnCheckpointIdentity {
    pub fn for_turn(session: &crate::model::AgentSession, turn_count: usize) -> Option<Self> {
        session
            .turns
            .iter()
            .find(|turn| turn.turn_count == turn_count)
            .map(|turn| Self {
                turn_id: turn.id,
                history_generation: session.history_generation,
            })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkspaceOperation {
    /// Recover a task's assigned checkout; new checkouts require explicit repair.
    RecoverTaskWorkspace {
        session_id: Uuid,
        #[ts(type = "string | null")]
        path: Option<PathBuf>,
        restore: bool,
    },

    StartLanding {
        id: uuid::Uuid,
        #[ts(type = "string")]
        cwd: PathBuf,
        base: Option<String>,
        strategy: crate::git::PullStrategy,
    },
    LandingJob { id: uuid::Uuid },
    LandingQueue {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    LandingSnapshot { queue_id: uuid::Uuid },
    CancelQueuedLanding { id: uuid::Uuid },
    QaDefaults {
        #[ts(type = "string")]
        cwd: PathBuf,
        preferred_branch: String,
    },
    QaStart {
        #[ts(type = "string")]
        cwd: PathBuf,
        branch: String,
    },
    QaFinish {
        #[ts(type = "string")]
        cwd: PathBuf,
        checkout: QaCheckout,
    },
    QaCheck {
        #[ts(type = "string")]
        cwd: PathBuf,
        checkout: QaCheckout,
    },
    QaPromote {
        #[ts(type = "string")]
        cwd: PathBuf,
        checkout: QaCheckout,
    },

    /// Resolve on the daemon host; a removed worktree falls back to its project.
    ResolveReferenceWorkspace {
        context: crate::model::ReferenceContext,
    },
    ResolveReferenceFile {
        context: crate::model::ReferenceContext,
        #[ts(type = "string")]
        path: PathBuf,
    },
    ListTree {
        #[ts(type = "string")]
        root: PathBuf,
        #[ts(type = "string[]")]
        expanded_paths: Vec<PathBuf>,
    },
    BrowseDirectory {
        #[ts(type = "string | null")]
        path: Option<PathBuf>,
    },
    ReadTextFile {
        #[ts(type = "string")]
        root: PathBuf,
        #[ts(type = "string")]
        relative_path: PathBuf,
    },
    /// Raw bytes of a workspace file, for content a text read cannot carry
    /// (images). The daemon caps the size and returns `File`.
    ReadBinaryFile {
        #[ts(type = "string")]
        root: PathBuf,
        #[ts(type = "string")]
        relative_path: PathBuf,
    },
    WriteTextFile {
        #[ts(type = "string")]
        root: PathBuf,
        #[ts(type = "string")]
        relative_path: PathBuf,
        content: String,
    },
    ListProjectFiles {
        #[ts(type = "string")]
        root: PathBuf,
        cap: usize,
        /// `WorkingTree` when absent, so peers from before the field existed
        /// keep their checkout listing.
        #[serde(default, skip_serializing_if = "ProjectFilesListing::is_working_tree")]
        listing: ProjectFilesListing,
    },
    /// Depth-limited directory listing under each root, for pickers that
    /// choose a directory rather than a file. Returns `Directories`.
    SearchDirectories {
        #[ts(type = "string[]")]
        roots: Vec<PathBuf>,
        max_depth: usize,
        cap: usize,
    },
    DiscoverSlashCommands {
        provider: ProviderKind,
        #[ts(type = "string")]
        project_root: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binary_override: Option<String>,
    },
    CreateProjectlessWorkspace {
        prompt: Option<String>,
    },
    MigrateProjectlessWorkspace {
        #[ts(type = "string")]
        path: PathBuf,
    },
    /// Zip a projectless task's workspace into `~/.goddard/archives` and
    /// remove the live directory, so an archived chat stops costing its
    /// files on disk while staying restorable. The directory survives a
    /// failed capture. Returns `Ack`.
    ArchiveProjectlessWorkspace {
        #[ts(type = "string")]
        path: PathBuf,
    },
    /// Extract a projectless task's archive back to `path`, recreating an
    /// empty directory when no archive was captured. `Bool` reports whether
    /// the directory exists because of this call — `false` while it still
    /// does.
    RestoreProjectlessWorkspace {
        #[ts(type = "string")]
        path: PathBuf,
    },
    /// Permanently drop a projectless task's workspace — the live directory
    /// and any archive of it — once nothing about the task remains.
    /// Returns `Ack`.
    DeleteProjectlessWorkspace {
        #[ts(type = "string")]
        path: PathBuf,
    },
    /// Branch names and checkout identity without worktree or history scans.
    InspectBranchMetadata {
        #[ts(type = "string")]
        cwd: PathBuf,
        /// Only repository, current branch, and detached HEAD are needed.
        #[serde(default, skip_serializing_if = "crate::model::is_false")]
        identity_only: bool,
    },
    /// Checkout identity and upstream divergence without worktree scans.
    InspectUpstreamStatus {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Complete branch snapshot, including upstream and worktree change counts.
    InspectBranches {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    CheckoutBranch {
        #[ts(type = "string")]
        cwd: PathBuf,
        branch: String,
        create: bool,
    },
    /// Hard-reset a linked worktree's detached HEAD to `base_ref` — an
    /// unstarted draft re-picking its base after the worktree was already
    /// created. HEAD stays detached, so branches other worktrees have
    /// checked out are valid targets, and working-tree changes are
    /// discarded. Returns `BranchChanged`.
    ResetWorktree {
        #[ts(type = "string")]
        path: PathBuf,
        base_ref: String,
    },
    CreateWorktree {
        #[ts(type = "string")]
        project_path: PathBuf,
        /// User-chosen worktree name. When `None`, the daemon generates a
        /// random one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Ref the worktree detaches at; `None` resolves the repository's
        /// default branch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_ref: Option<String>,
        /// Fast-forward the local default branch to its tracking branch
        /// before the worktree bases on it. `false` matches older clients
        /// that did not send the field.
        #[serde(default)]
        sync_default_branch: bool,
        /// Additional local branches that get the same fast-forward when one
        /// is the resolved base. Empty matches older clients.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sync_branches: Vec<String>,
    },
    /// Create a linked worktree that adopts `project_path`'s checkout state:
    /// based on its HEAD commit with uncommitted — including untracked —
    /// files carried over unstaged. Used to move a session that started in
    /// the ordinary checkout into a worktree without losing its work in
    /// progress; the source checkout keeps its own copy. Returns
    /// `WorktreeCreated`.
    CreateWorktreeFromCheckout {
        #[ts(type = "string")]
        project_path: PathBuf,
        /// User-chosen worktree name. When `None`, the daemon generates a
        /// random one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Remove a linked worktree created by `CreateWorktree`. Git refuses to
    /// remove a dirty worktree, making this safe to call on abandonment.
    /// `force` overrides that refusal — only for worktrees whose content is
    /// a discardable copy or fully captured in a ref.
    RemoveWorktree {
        #[ts(type = "string")]
        path: PathBuf,
        /// `false` matches older clients that did not send the field.
        #[serde(default)]
        force: bool,
    },
    /// Recreate a worktree's directory when it was deleted outside the app.
    /// `path` is the session's stored project path inside the worktree; the
    /// call is a no-op while it still exists. A recreated worktree checks
    /// out `branch` when it still exists and otherwise comes up detached at
    /// `base_ref` — typically the session's latest checkpoint — falling back
    /// to the repository's default branch.
    EnsureWorktree {
        #[ts(type = "string")]
        project_path: PathBuf,
        #[ts(type = "string")]
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_ref: Option<String>,
    },
    /// The repository `cwd` belongs to, identified by its shared Git
    /// directory — equal across every linked worktree and checkout of one
    /// repository, different across repositories. Returns `GitCommonDir`;
    /// `None` outside a Git repository.
    GitCommonDir {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// The repository's worktrees — the ordinary checkout and each linked
    /// one — with per-checkout status for the Projects page's worktree
    /// table. Returns `RepoWorktrees`; `None` outside a Git repository.
    ListWorktrees {
        #[ts(type = "string")]
        cwd: PathBuf,
        /// Skip per-checkout status and commit-time reads for pickers.
        /// Absent on older clients, which retain the enriched table listing.
        #[serde(default)]
        skip_status: bool,
    },
    /// Local branches and remote-tracking refs for the Projects page's
    /// branch table. Returns `RepoBranches`; `None` outside a Git
    /// repository.
    ListRepoBranches {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// `git fetch --prune <remote>`: refresh one remote's tracking refs and
    /// drop the ones it deleted.
    FetchRemote {
        #[ts(type = "string")]
        cwd: PathBuf,
        remote: String,
    },
    /// Delete local branches — `git branch -d` each, `-D` when `force`.
    /// A branch Git refuses, such as one checked out in a worktree or one
    /// unmerged without `force`, comes back in `BranchDeletions.failures`
    /// rather than failing the batch.
    DeleteBranches {
        #[ts(type = "string")]
        cwd: PathBuf,
        names: Vec<String>,
        /// `false` matches older clients that did not send the field.
        #[serde(default)]
        force: bool,
    },
    /// `git worktree prune`: drop worktree registrations whose directories
    /// were deleted outside the app.
    PruneWorktrees {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// `git worktree repair`: re-link worktree administrative files after
    /// the main checkout or its linked worktrees moved — a relocated project
    /// leaves each worktree's `.git` file pointing at the old path. `paths`
    /// are the linked worktrees' current roots.
    RepairWorktrees {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(type = "string[]")]
        paths: Vec<PathBuf>,
    },
    InspectCommit {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Lightweight dirty/unpushed status for sidebar badges; cheaper than
    /// `InspectCommit`, which also computes diff numstats. `base` is the
    /// worktree's recorded base branch: commits whose patch reached it under
    /// a rewritten SHA — the base was rebased — don't count as unpushed.
    InspectCheckoutStatus {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// The dirty-file list and unpushed commit subjects an archive
    /// confirmation shows; `None` outside a work tree. `base` matches
    /// `InspectCheckoutStatus`.
    InspectArchivePreview {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        /// Only the emptiness of both lists together is meaningful. The
        /// daemon can return the first reason the worktree needs preserving.
        #[serde(default, skip_serializing_if = "crate::model::is_false")]
        eligibility_only: bool,
    },
    /// Reproducible-output directories (dependency installs, build
    /// artifacts) under `cwd` — git-ignored and on the daemon's
    /// known-reproducible name list — each with its on-disk size.
    /// Returns `Reclaimable`; `entries` is empty outside a Git checkout.
    InspectReclaimable {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Delete directories an earlier `InspectReclaimable` reported. The
    /// daemon re-derives the safe set and removes only the `paths` still
    /// in it, so a directory that stopped qualifying since the scan is
    /// skipped rather than deleted. Returns `Reclaim`.
    ReclaimPaths {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[ts(type = "string[]")]
        paths: Vec<PathBuf>,
    },
    /// On-disk size of the session's task scratch pool — the daemon-owned
    /// `scratch/<root-task-id>` directory `agentScratch` hands out. Its
    /// safety hinge is ownership rather than the git-ignored allowlist:
    /// every byte under it is reproducible by contract. Returns
    /// `TaskScratch` with zero bytes for unknown, archived, or empty
    /// pools.
    InspectTaskScratch {
        session_id: Uuid,
    },
    /// Delete the session's task scratch pool and return the freed bytes —
    /// the scratch counterpart of `ReclaimPaths`, resolving the session to
    /// its root task server-side so a stale or foreign path can never be
    /// targeted. Returns `Reclaim`.
    ReclaimTaskScratch {
        session_id: Uuid,
    },
    GenerateCommitMessage {
        #[ts(type = "string")]
        cwd: PathBuf,
        include_unstaged: bool,
        invocation: AgentInvocation,
    },
    GenerateSessionTitle {
        #[ts(type = "string")]
        cwd: PathBuf,
        current_title: String,
        user_request: String,
        completion: String,
        invocation: AgentInvocation,
    },
    /// One-shot agent generation of a shell command for a terminal's
    /// command bar. `scrollback` is the client's recent terminal output and
    /// `shell` the PTY's shell name — both arrive already bounded.
    GenerateTerminalCommand {
        #[ts(type = "string")]
        cwd: PathBuf,
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scrollback: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
        invocation: AgentInvocation,
    },
    Commit {
        #[ts(type = "string")]
        cwd: PathBuf,
        message: String,
        include_unstaged: bool,
        push: bool,
    },
    Push {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Push a base branch to its tracked upstream — the landed notice's
    /// follow-up after `Land` moves `base`. Unlike `Push`, which sends the
    /// checkout's current branch, this pushes `base` wherever it lives:
    /// inside its owning checkout when one exists, else by explicit refspec
    /// from `cwd`. `Rejected` means the remote refused a non-fast-forward —
    /// `SyncBase` then `PushBase` is the recovery.
    PushBase {
        #[ts(type = "string")]
        cwd: PathBuf,
        base: String,
    },
    /// Sync a base branch with its upstream: `git pull` inside the checkout
    /// that owns `base`, so a stopped integration and its conflict markers
    /// land where the branch lives. Fails when no checkout owns `base`.
    SyncBase {
        #[ts(type = "string")]
        cwd: PathBuf,
        base: String,
        strategy: PullStrategy,
    },
    /// The base branch's upstream and ahead count for the landed notice's
    /// push affordance — a read against local refs, no fetch.
    BasePushState {
        #[ts(type = "string")]
        cwd: PathBuf,
        base: String,
    },
    /// Refresh `base`'s remote-tracking ref with a scoped
    /// `git fetch <remote> <branch>`, so divergence reads describe the
    /// remote as it is now rather than as of the last manual fetch. Only
    /// the tracking ref and FETCH_HEAD move — the local base and the
    /// working tree are untouched. Returns `Bool`: `false` when `base`
    /// tracks a local branch or nothing at all.
    FetchUpstream {
        #[ts(type = "string")]
        cwd: PathBuf,
        base: String,
    },
    /// The Git panel's one-pass working-tree read: branch, upstream counts,
    /// and both change lists. `None` outside a work tree. `base` is the
    /// session's recorded base branch — the snapshot's land target falls back
    /// to the repository's default branch when it is absent or stale.
    InspectGitPanel {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// Whether the turn introduced a commit still available to land.
    InspectTurnLand {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
        turn_count: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    StageFile {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
    },
    UnstageFile {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
    },
    /// Drop every change a path carries — staged and unstaged — restoring it
    /// to HEAD, or deleting it outright when it is untracked. Destructive;
    /// callers confirm first. Returns `Ack`.
    DiscardFile {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
    },
    /// A file's blob at `git_ref` (`git show ref:path`), for read-only views
    /// of a committed version. Returns `TextFile`.
    ReadFileAtRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
        git_ref: String,
    },
    /// Append `path` to the repository's root `.gitignore` when it is not
    /// already listed. Returns `Ack`.
    IgnoreFile {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
    },
    /// Integrate upstream changes (`git pull --rebase` or `--no-rebase`).
    /// An upstream with nothing HEAD lacks reports `UpToDate` — the fetch
    /// ran but no merge or rebase did. `Conflict` means an integration is
    /// still in progress; `AbortSync` or the agent has to resolve it before
    /// anything else can commit.
    PullUpstream {
        #[ts(type = "string")]
        cwd: PathBuf,
        strategy: PullStrategy,
        /// Manual suggestion: recheck a clean, strictly-behind checkout and
        /// refuse any integration requiring a merge or rebase.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fast_forward_only: Option<bool>,
    },
    /// Abort whichever integration is mid-flight (`rebase --abort` or
    /// `merge --abort`). No-op when none is.
    AbortSync {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Land the checkout's commits on its base branch: rebase onto it — or
    /// merge it in with `PullStrategy::Merge` — then fast-forward the base to
    /// the result. `base` is the session's recorded base branch; `None`
    /// resolves the repository's default branch. `Conflict` means the
    /// integration is still in progress and owns the conflicted working tree.
    Land {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        strategy: PullStrategy,
    },
    /// Move the checkout onto a different base branch without landing:
    /// `git rebase --onto <base> <onto>` replays the commits past `onto` —
    /// the session's recorded old base, with the merge-base of HEAD and
    /// `base` as the daemon's fallback when it is absent or stale.
    /// `PullStrategy::Merge` merges `base` in instead of replaying. The
    /// base is not fast-forwarded and the working tree must be clean.
    /// `Conflict` means the integration is still in progress and owns the
    /// conflicted working tree.
    RebaseOnto {
        #[ts(type = "string")]
        cwd: PathBuf,
        /// The new base — a local branch.
        base: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        onto: Option<String>,
        strategy: PullStrategy,
    },
    /// `git log` for HEAD, paged: `skip` leading entries are skipped and at
    /// most `limit` are returned.
    ListCommits {
        #[ts(type = "string")]
        cwd: PathBuf,
        skip: usize,
        limit: usize,
        /// Skip line counts for lists that resolve previews on demand.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata_only: Option<bool>,
    },
    /// `git log` for the selected new-task base branch, paged. `None` resolves
    /// the same default base branch used when creating a worktree.
    ListBaseCommits {
        #[ts(type = "string")]
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        skip: usize,
        limit: usize,
        /// Skip line counts for lists that resolve previews on demand.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata_only: Option<bool>,
    },
    /// Search commit metadata from the selected refs on the workspace host.
    SearchCommits {
        #[ts(type = "string")]
        cwd: PathBuf,
        scope: CommitSearchScope,
        query: String,
        offset: usize,
    },
    /// `git log` for `@{upstream} --not HEAD`, paged like `ListCommits`:
    /// the commits the tracking branch has that the checkout lacks.
    ListUpstreamCommits {
        #[ts(type = "string")]
        cwd: PathBuf,
        skip: usize,
        limit: usize,
    },
    /// Whether a workspace file is reachable on the `origin` remote — the
    /// `blob/` URL ingredients a host like GitHub can actually serve —
    /// checked against local remote-tracking refs (the last fetch). Returns
    /// `RemoteFile`; `file` is `None` when no `origin` ref carries the
    /// path: untracked, uncommitted, or only in unpushed commits.
    ResolveRemoteFile {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
    },
    /// One file's working-tree diff for the Git panel's hover preview.
    /// `staged` selects `--cached`; an unstaged path with no index entry is
    /// diffed as a new file.
    FileDiff {
        #[ts(type = "string")]
        cwd: PathBuf,
        path: String,
        staged: bool,
    },
    /// One commit's diff (`git show`) for the Git panel's diff modal.
    CommitDiff {
        #[ts(type = "string")]
        cwd: PathBuf,
        sha: String,
    },
    /// One commit's metadata for transcript references and the diff modal.
    CommitEntry {
        #[ts(type = "string")]
        cwd: PathBuf,
        sha: String,
    },
    /// The QA review queue: `origin/<qa branch>` commits not yet on the
    /// base branch, oldest first, each with its approval state from
    /// `refs/notes/qa`. The daemon's `qa_branch` setting names the branch.
    /// Fetches `origin` first so the view is fresh; `None` outside a
    /// repository.
    ReviewQueue {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// Record an approval note for `sha` on `refs/notes/qa` and push it.
    /// Returns the refreshed queue.
    ReviewApprove {
        #[ts(type = "string")]
        cwd: PathBuf,
        sha: String,
    },
    /// Record a rejection note for `sha`, revert it on the QA branch, and
    /// push both. Returns the refreshed queue.
    ReviewReject {
        #[ts(type = "string")]
        cwd: PathBuf,
        sha: String,
    },
    /// Fast-forward the base branch to the approved frontier. Returns
    /// the refreshed queue; errors when the push is rejected (the base
    /// moved without the QA branch — a hotfix it must integrate first).
    ReviewPromote {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    CaptureTurnStart {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
        turn_count: usize,
        #[serde(default)]
        #[ts(type = "number | null")]
        history_generation: Option<u64>,
    },
    CaptureTurn {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
        turn_count: usize,
        #[serde(default)]
        untouched: bool,
        #[serde(default)]
        identity: Option<TurnCheckpointIdentity>,
    },
    CaptureRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        git_ref: String,
    },
    /// Archive only committed content, preserving HEAD as the snapshot's
    /// parent. Uncommitted files are intentionally excluded.
    CaptureCommittedRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        git_ref: String,
    },
    RestoreRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        git_ref: String,
    },
    HasRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        git_ref: String,
    },
    SessionTurnRefs {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
    },
    DeleteRef {
        #[ts(type = "string")]
        cwd: PathBuf,
        git_ref: String,
    },
    DeleteTurnRefsAfter {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
        retained_turn_count: usize,
        previous_turn_count: usize,
    },
    DeleteSessionRefs {
        #[ts(type = "string")]
        cwd: PathBuf,
        session_id: Uuid,
    },
    CopySessionRefs {
        #[ts(type = "string")]
        cwd: PathBuf,
        source_session_id: Uuid,
        target_session_id: Uuid,
        through_turn_count: usize,
    },
    CollectReviewDiff {
        #[ts(type = "string")]
        cwd: PathBuf,
        source: ReviewDiffSource,
    },
    /// Pull requests whose head branch is `head_branch`, as the repository's
    /// host reports them through its CLI. Read-only; the host is never
    /// written to.
    ListPullRequests {
        #[ts(type = "string")]
        cwd: PathBuf,
        head_branch: String,
    },
    /// The GitHub repository `cwd` belongs to, via `gh repo view`. Returns
    /// `GitHubRepo`; `availability` explains an absent repo so the caller can
    /// hint at installing or authenticating `gh` rather than guessing.
    ResolveGitHubRepo {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    ListGitHubActivity {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    GetGitHubRelease {
        #[ts(type = "string")]
        cwd: PathBuf,
        tag: String,
    },
    GetGitHubWorkflowRun {
        #[ts(type = "string")]
        cwd: PathBuf,
        run_id: u64,
    },
    /// Repo-wide issue list for the GitHub browser. `query` is passed to
    /// `gh issue list --search`.
    ListIssues {
        #[ts(type = "string")]
        cwd: PathBuf,
        state: WorkItemQueryState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
    /// One issue with body and comments.
    GetIssue {
        #[ts(type = "string")]
        cwd: PathBuf,
        number: u64,
    },
    /// The repo's `.github/ISSUE_TEMPLATE` entries — Markdown templates,
    /// YAML form stubs, and `config.yml` contact links — read from the
    /// checkout so a linked worktree's own templates apply. Returns
    /// `IssueTemplates`.
    ListIssueTemplates {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    /// `gh issue create`: the GitHub surface's second write after
    /// `PostWorkItemComment`, with the same contract — a failure is an
    /// error carrying the CLI's own wording. Returns `IssueCreated`.
    CreateIssue {
        #[ts(type = "string")]
        cwd: PathBuf,
        input: CreateIssueInput,
    },
    /// Repo-wide pull-request list for the GitHub browser. The branch-scoped
    /// sidebar scan keeps using `ListPullRequests`.
    ListRepoPullRequests {
        #[ts(type = "string")]
        cwd: PathBuf,
        state: WorkItemQueryState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
    /// One pull request with body, comments, checks, commits, and changed
    /// files.
    GetPullRequest {
        #[ts(type = "string")]
        cwd: PathBuf,
        number: u64,
    },
    /// Post a comment on an issue or pull request — the GitHub surface's one
    /// write. Unlike the reads a failure is an error carrying the CLI's own
    /// wording, since the user is waiting on the result.
    PostWorkItemComment {
        #[ts(type = "string")]
        cwd: PathBuf,
        kind: WorkItemKind,
        number: u64,
        body: String,
    },
    /// `git fetch origin +pull/<number>/head:<branch>`: materialize a pull
    /// request's head as a local branch so a task can work it without
    /// touching the user's checkout. `pull/*` refs resolve on `origin` for
    /// same-repo and fork pull requests alike. Returns `Ack`.
    FetchPullRequestHead {
        #[ts(type = "string")]
        cwd: PathBuf,
        number: u64,
        branch: String,
    },
    /// The authenticated user's GitHub notification inbox — user-level, so
    /// it takes no `cwd`. `etag`/`if_modified_since` replay the previous
    /// poll's validators for a free 304; `all` includes read threads
    /// (GitHub cannot distinguish read from done). Returns `Notifications`.
    ListNotifications {
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        etag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_modified_since: Option<String>,
    },
    /// Mark one thread read. Returns `Ack`.
    MarkNotificationRead {
        thread_id: String,
    },
    /// Mark one thread done — irreversible; the thread leaves the inbox.
    /// Returns `Ack`.
    MarkNotificationDone {
        thread_id: String,
    },
    /// Mark every thread in `repo` ("owner/name") read — the inbox's one
    /// bulk write, matching the per-repo-group affordance. Returns `Ack`.
    MarkRepoNotificationsRead {
        repo: String,
    },
    /// Mark every thread read. Returns `Ack`.
    MarkAllNotificationsRead,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkspaceResult {
    TaskWorkspace {
        workspace: Option<crate::model::SessionWorkspace>,
    },

    LandingJob { job: Option<crate::landing::LandingJob> },
    LandingQueue { snapshot: crate::landing::LandingQueueSnapshot },
    LandingCanceled { outcome: crate::landing::CancelLandingOutcome },
    QaDefaults {
        config: QaConfig,
    },
    QaStarted {
        checkout: QaCheckout,
    },

    ReferenceWorkspace {
        #[ts(type = "string")]
        path: PathBuf,
    },
    Ack,
    WorkingTree {
        entries: Vec<WorkingTreeEntry>,
    },
    Directory {
        #[ts(type = "string")]
        path: PathBuf,
        #[ts(type = "string | null")]
        parent: Option<PathBuf>,
        #[ts(type = "string")]
        home: PathBuf,
        #[ts(type = "string")]
        filesystem_root: PathBuf,
        entries: Vec<WorkingTreeEntry>,
    },
    TextFile {
        content: String,
    },
    /// Raw file bytes, base64-encoded on the wire — the binary counterpart
    /// of `TextFile`.
    File {
        #[serde(with = "crate::protocol::base64_bytes")]
        #[ts(type = "string")]
        data: Vec<u8>,
    },
    ProjectFiles {
        entries: Vec<FileEntry>,
    },
    Directories {
        #[ts(type = "string[]")]
        paths: Vec<PathBuf>,
    },
    SlashCommands {
        commands: Vec<SlashCommand>,
    },
    ProjectlessWorkspace {
        #[ts(type = "string")]
        cwd: PathBuf,
    },
    BranchMetadata {
        snapshot: Option<BranchMetadata>,
    },
    UpstreamStatus {
        snapshot: Option<BranchUpstreamSnapshot>,
    },
    Branches {
        snapshot: Option<BranchSnapshot>,
    },
    BranchChanged {
        snapshot: BranchSnapshot,
    },
    WorktreeCreated {
        worktree: CreatedWorktree,
    },
    /// `created` is true when the worktree directory had to be recreated.
    /// `branch` reports the checkout it came up in — `None` for a detached
    /// HEAD — and is only meaningful when `created`.
    WorktreeEnsured {
        created: bool,
        branch: Option<String>,
    },
    CommitSnapshot {
        snapshot: CommitSnapshot,
    },
    /// `None` when `cwd` is not inside a Git repository.
    CheckoutStatus {
        status: Option<CheckoutStatus>,
    },
    /// `None` when `cwd` is not inside a Git repository.
    ArchivePreview {
        preview: Option<ArchivePreview>,
    },
    Reclaimable {
        entries: Vec<ReclaimablePath>,
    },
    /// `reclaimed_bytes` sums the removed directories' pre-delete sizes;
    /// `failures` carries one entry per path the delete could not remove.
    Reclaim {
        reclaimed_bytes: u64,
        failures: Vec<ReclaimFailure>,
    },
    /// A task scratch pool's location and on-disk size, as reported by
    /// `InspectTaskScratch`. `bytes` is zero when the pool is absent or
    /// its task no longer qualifies.
    TaskScratch {
        #[ts(type = "string")]
        path: PathBuf,
        bytes: u64,
    },
    CommitMessage {
        message: String,
    },
    SessionTitle {
        title: String,
    },
    TerminalCommand {
        command: String,
    },
    /// `None` when `cwd` is not inside a Git repository.
    GitPanel {
        snapshot: Option<GitPanelSnapshot>,
    },
    /// `None` when no `origin` remote-tracking ref carries the file, or
    /// `cwd` is not inside a Git repository.
    RemoteFile {
        file: Option<RemoteFileRef>,
    },
    Pull {
        outcome: PullOutcome,
    },
    PushBase {
        outcome: PushBaseOutcome,
    },
    /// `checkout` is the working tree `SyncBase` ran in — the one owning
    /// `base` — so conflict paths are relative to it.
    SyncBase {
        #[ts(type = "string")]
        checkout: PathBuf,
        outcome: PullOutcome,
    },
    BasePushState {
        state: BasePushState,
    },
    Land {
        outcome: LandOutcome,
    },
    Rebase {
        outcome: RebaseOutcome,
    },
    Commits {
        entries: Vec<CommitEntry>,
    },
    CommitSearch {
        entries: Vec<CommitEntry>,
        next_offset: Option<usize>,
    },
    CommitEntry {
        entry: CommitEntry,
    },
    /// `None` when `cwd` is not inside a Git repository.
    ReviewQueue {
        queue: Option<ReviewQueue>,
    },
    Checkpoint {
        checkpoint: Checkpoint,
    },
    Bool {
        value: bool,
    },
    TurnRefs {
        turn_counts: Vec<usize>,
    },
    ReviewDiff {
        data: ReviewDiffData,
    },
    /// `None` when the host could not be read — its CLI is missing,
    /// unauthenticated, or the directory is not a repository it knows — which
    /// is different from `Some(vec![])`, a host that answered "no pull
    /// requests".
    PullRequests {
        entries: Option<Vec<PullRequestSummary>>,
    },
    /// `repo` is `None` when `cwd` has no GitHub remote `gh` can resolve;
    /// `availability` says whether that is a `gh` problem or just "not
    /// GitHub".
    GitHubRepo {
        repo: Option<GitHubRepoRef>,
        availability: GitHubAvailability,
    },
    GitHubActivity {
        releases: Option<Vec<GitHubRelease>>,
        runs: Option<Vec<GitHubWorkflowRun>>,
    },
    GitHubRelease {
        detail: Option<GitHubRelease>,
    },
    GitHubWorkflowRun {
        detail: Option<GitHubWorkflowRun>,
    },
    /// `None` when the host could not be read — same "unknown is not empty"
    /// contract as `PullRequests`.
    Issues {
        entries: Option<Vec<IssueSummary>>,
    },
    Issue {
        detail: Option<IssueDetail>,
    },
    /// `entries` is empty for a checkout without templates — and outside a
    /// checkout entirely; `blank_issues_enabled` reports `config.yml`'s
    /// flag, `true` when the file is absent.
    IssueTemplates {
        entries: Vec<IssueTemplate>,
        blank_issues_enabled: bool,
    },
    /// The URL `gh issue create` printed; `number` is parsed from its last
    /// path segment — `None` when stdout was not a recognizable issue URL.
    IssueCreated {
        number: Option<u64>,
        url: String,
    },
    PullRequest {
        detail: Option<PullRequestDetail>,
    },
    /// `None` when `cwd` is not inside a Git repository.
    RepoWorktrees {
        entries: Option<Vec<RepoWorktree>>,
    },
    /// `None` when `cwd` is not inside a Git repository.
    GitCommonDir {
        #[ts(type = "string | null")]
        dir: Option<PathBuf>,
    },
    /// `None` when `cwd` is not inside a Git repository.
    RepoBranches {
        entries: Option<Vec<RepoBranch>>,
    },
    /// One entry per branch Git refused to delete; an empty list means every
    /// requested branch is gone.
    BranchDeletions {
        failures: Vec<BranchDeleteFailure>,
    },
    Notifications {
        poll: NotificationPoll,
    },
}

/// Install and serve in separate shells so a failed installation never starts
/// the server, including when either editable command contains multiple lines.
pub fn qa_server_command(config: &QaConfig) -> crate::custom_commands::CustomCommand {
    #[cfg(not(windows))]
    let (script, shell) = {
        let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
        let dev = format!("sh -c {}", quote(&config.dev_command));
        let script = if config.install_command.is_empty() {
            dev
        } else {
            format!("sh -c {} && {dev}", quote(&config.install_command))
        };
        (script, "/bin/sh")
    };
    #[cfg(windows)]
    let (script, shell) = {
        let quote = |value: &str| format!("'{}'", value.replace('\'', "''"));
        let dev = format!(
            "powershell.exe -NoProfile -Command {}",
            quote(&config.dev_command)
        );
        let script = if config.install_command.is_empty() {
            dev
        } else {
            let install = quote(&config.install_command);
            format!("powershell.exe -NoProfile -Command {install}; if ($?) {{ {dev} }}")
        };
        (script, "powershell.exe")
    };
    let mut command = crate::custom_commands::CustomCommand::new(script);
    command.shell = Some(shell.into());
    command
}
