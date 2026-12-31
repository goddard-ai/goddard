//! Daemon-owned workspace filesystem and Git API.
//!
//! Paths in this module always name resources on the daemon host. A client
//! may display them, but must never reinterpret them against its own machine.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Output;

use anyhow::{Context as _, anyhow, bail};
use waku_git::process::GitCommand as _;

const MAX_HYDRATED_PATCH_BYTES: usize = 32 * 1024 * 1024;
// Leave room for the response envelope after JSON string escaping.
const MAX_REVIEW_WIRE_BYTES: usize = waku_protocol::MAX_WIRE_MESSAGE_BYTES - 64 * 1024;
/// Binary reads base64-encode on the wire; 32 MiB stays well under
/// `MAX_WIRE_MESSAGE_BYTES` (48 MiB) once encoded.
const MAX_BINARY_FILE_BYTES: u64 = 32 * 1024 * 1024;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub use waku_protocol::workspace::{
    ReclaimFailure, ReclaimablePath, ReviewDiffData, ReviewDiffSource, WorkingTreeEntry,
    WorkspaceOperation, WorkspaceResult,
};

fn reference_workspace(context: &waku_protocol::model::ReferenceContext) -> PathBuf {
    context
        .worktree
        .as_ref()
        .filter(|path| path.is_dir())
        .unwrap_or(&context.project_root)
        .clone()
}

fn reference_file(context: &waku_protocol::model::ReferenceContext, path: &Path) -> PathBuf {
    let workspace = reference_workspace(context);
    if !path.is_absolute() {
        return workspace.join(path);
    }
    let relative = path
        .strip_prefix(context.workspace())
        .ok()
        .or_else(|| path.strip_prefix(&context.project_root).ok());
    if let Some(relative) = relative {
        let preferred = workspace.join(relative);
        if preferred.exists() || !path.exists() {
            return preferred;
        }
    }
    // An absolute citation can name another checkout of the same file. Use
    // its repository-relative suffix only when the employee's copy exists.
    if let Some(parent) = path.parent()
        && let Ok(output) = crate::command_env::search_path_command("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(parent)
            .git_read_output()
        && output.status.success()
    {
        let root = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        let canonical_path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(relative) = canonical_path.strip_prefix(root) {
            let preferred = workspace.join(relative);
            if preferred.exists() {
                return preferred;
            }
        }
    }
    path.to_path_buf()
}

/// `qa_branch` is the daemon's configured review-train branch — only the
/// `Review*` operations read it.
pub fn execute(operation: WorkspaceOperation, qa_branch: &str) -> anyhow::Result<WorkspaceResult> {
    Ok(match operation {
        WorkspaceOperation::RecoverTaskWorkspace { .. } => {
            bail!("task workspace recovery requires the session daemon")
        }

        WorkspaceOperation::StartLanding { id, cwd, base, strategy } => WorkspaceResult::LandingJob {
            job: Some(waku_git::git_panel::enqueue_land(&cwd, id, None, base.as_deref(), strategy)?),
        },
        WorkspaceOperation::LandingJob { id } => WorkspaceResult::LandingJob { job: waku_git::landing_queue::job(id)? },
        WorkspaceOperation::LandingQueue { cwd } => WorkspaceResult::LandingQueue { snapshot: waku_git::landing_queue::inspect(&cwd)? },
        WorkspaceOperation::LandingSnapshot { queue_id } => WorkspaceResult::LandingQueue { snapshot: waku_git::landing_queue::snapshot(queue_id)? },
        WorkspaceOperation::CancelQueuedLanding { id } => WorkspaceResult::LandingCanceled { outcome: waku_git::landing_queue::cancel(id)? },
        WorkspaceOperation::QaDefaults {
            cwd,
            preferred_branch,
        } => WorkspaceResult::QaDefaults {
            config: waku_vcs::qa::defaults(&cwd, &preferred_branch)?,
        },
        WorkspaceOperation::QaStart {
            cwd,
            branch,
            primary_checkout,
        } => WorkspaceResult::QaStarted {
            checkout: waku_vcs::qa::start_in(&cwd, &branch, primary_checkout)?,
        },
        WorkspaceOperation::QaFinish { cwd, checkout } => {
            waku_vcs::qa::finish(&cwd, &checkout)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::QaCheck { cwd, checkout } => {
            waku_vcs::qa::unchanged(&cwd, &checkout)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::QaPromote { cwd, checkout } => {
            waku_vcs::qa::promote(&cwd, &checkout)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::ResolveReferenceFile { context, path } => {
            WorkspaceResult::ReferenceWorkspace {
                path: reference_file(&context, &path),
            }
        }
        WorkspaceOperation::ResolveReferenceWorkspace { context } => {
            WorkspaceResult::ReferenceWorkspace {
                path: reference_workspace(&context),
            }
        }
        WorkspaceOperation::ListTree {
            root,
            expanded_paths,
        } => WorkspaceResult::WorkingTree {
            entries: list_tree(&root, &expanded_paths.into_iter().collect()),
        },
        WorkspaceOperation::BrowseDirectory { path } => {
            let home = dirs::home_dir().ok_or_else(|| anyhow!("home directory is unavailable"))?;
            let path =
                dunce::canonicalize(path.as_deref().unwrap_or(&home)).with_context(|| {
                    format!(
                        "could not open directory {}",
                        path.as_deref().unwrap_or(&home).display()
                    )
                })?;
            if !fs::metadata(&path)?.is_dir() {
                bail!("not a directory: {}", path.display());
            }
            let filesystem_root = path
                .ancestors()
                .last()
                .map(Path::to_owned)
                .unwrap_or_else(|| path.clone());
            WorkspaceResult::Directory {
                parent: path.parent().map(Path::to_owned),
                entries: list_directory(&path)?,
                path,
                home,
                filesystem_root,
            }
        }
        WorkspaceOperation::ReadTextFile {
            root,
            relative_path,
        } => WorkspaceResult::TextFile {
            content: fs::read_to_string(resolve_workspace_path(&root, &relative_path)?)?,
        },
        WorkspaceOperation::ReadBinaryFile {
            root,
            relative_path,
        } => {
            let path = resolve_workspace_path(&root, &relative_path)?;
            let size = fs::metadata(&path)?.len();
            if size > MAX_BINARY_FILE_BYTES {
                bail!("file is too large to preview ({size} bytes, limit {MAX_BINARY_FILE_BYTES})");
            }
            let data = fs::read(&path)?;
            if data.len() as u64 > MAX_BINARY_FILE_BYTES {
                bail!("file grew past the preview size limit while reading");
            }
            WorkspaceResult::File { data }
        }
        WorkspaceOperation::WriteTextFile {
            root,
            relative_path,
            content,
        } => {
            fs::write(resolve_workspace_path(&root, &relative_path)?, content)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::ListProjectFiles { root, cap, listing } => {
            WorkspaceResult::ProjectFiles {
                entries: crate::composer_complete::list_project_files(&root, cap, &listing),
            }
        }
        WorkspaceOperation::SearchDirectories {
            roots,
            max_depth,
            cap,
        } => WorkspaceResult::Directories {
            paths: search_directories(&roots, max_depth, cap),
        },
        WorkspaceOperation::DiscoverSlashCommands {
            provider,
            project_root,
            binary_override,
        } => WorkspaceResult::SlashCommands {
            commands: crate::composer_complete::discover_slash_commands(
                provider,
                &project_root,
                binary_override.as_deref(),
            ),
        },
        WorkspaceOperation::CreateProjectlessWorkspace { prompt } => {
            WorkspaceResult::ProjectlessWorkspace {
                cwd: crate::projectless::create_workspace(prompt.as_deref())?.cwd,
            }
        }
        WorkspaceOperation::MigrateProjectlessWorkspace { path } => {
            WorkspaceResult::ProjectlessWorkspace {
                cwd: crate::projectless::migrate_workspace(&path)?.cwd,
            }
        }
        WorkspaceOperation::ArchiveProjectlessWorkspace { path } => {
            crate::projectless::archive_workspace(&path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::RestoreProjectlessWorkspace { path } => WorkspaceResult::Bool {
            value: crate::projectless::restore_workspace(&path)?,
        },
        WorkspaceOperation::DeleteProjectlessWorkspace { path } => {
            crate::projectless::remove_workspace(&path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::InspectTerminalPackage { cwd } => WorkspaceResult::TerminalPackage {
            name: crate::terminal_package::nearest_package_name(&cwd),
            shell: crate::command_env::default_terminal_shell()
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned),
            home: dirs::home_dir().and_then(|path| path.to_str().map(str::to_owned)),
        },
        WorkspaceOperation::InspectBranchMetadata { cwd, identity_only } => {
            WorkspaceResult::BranchMetadata {
                snapshot: if identity_only {
                    crate::git_branch::inspect_identity(&cwd)?
                } else {
                    crate::git_branch::inspect_metadata(&cwd)?
                },
            }
        }
        WorkspaceOperation::InspectUpstreamStatus { cwd } => WorkspaceResult::UpstreamStatus {
            snapshot: crate::git_branch::inspect_upstream(&cwd)?,
        },
        WorkspaceOperation::InspectBranches { cwd } => WorkspaceResult::Branches {
            snapshot: crate::git_branch::inspect(&cwd)?,
        },
        WorkspaceOperation::CheckoutBranch {
            cwd,
            branch,
            create,
        } => WorkspaceResult::BranchChanged {
            snapshot: if create {
                crate::git_branch::create_and_checkout(&cwd, &branch)?
            } else {
                crate::git_branch::checkout(&cwd, &branch)?
            },
        },
        WorkspaceOperation::ResetWorktree { path, base_ref } => WorkspaceResult::BranchChanged {
            snapshot: crate::git_branch::reset_to_base(&path, &base_ref)?,
        },
        WorkspaceOperation::CreateWorktree {
            project_path,
            name,
            base_ref,
            sync_default_branch,
            sync_branches,
        } => WorkspaceResult::WorktreeCreated {
            worktree: crate::worktree::create(
                &project_path,
                name.as_deref(),
                base_ref.as_deref(),
                sync_default_branch,
                &sync_branches,
            )?,
        },
        WorkspaceOperation::CreateWorktreeFromCheckout { project_path, name } => {
            WorkspaceResult::WorktreeCreated {
                worktree: crate::worktree::create_from_checkout(&project_path, name.as_deref())?,
            }
        }
        WorkspaceOperation::RemoveWorktree { path, force } => {
            crate::worktree::remove(&path, force)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::EnsureWorktree {
            project_path,
            path,
            branch,
            base_ref,
        } => match crate::worktree::ensure(
            &project_path,
            &path,
            branch.as_deref(),
            base_ref.as_deref(),
        )? {
            Some(branch) => WorkspaceResult::WorktreeEnsured {
                created: true,
                branch,
            },
            None => WorkspaceResult::WorktreeEnsured {
                created: false,
                branch: None,
            },
        },
        WorkspaceOperation::GitCommonDir { cwd } => WorkspaceResult::GitCommonDir {
            dir: crate::repo::common_git_dir(&cwd)?,
        },
        WorkspaceOperation::ListWorktrees { cwd, skip_status } => WorkspaceResult::RepoWorktrees {
            entries: crate::repo::list_worktrees(&cwd, !skip_status)?,
        },
        WorkspaceOperation::ListRepoBranches { cwd } => WorkspaceResult::RepoBranches {
            entries: crate::repo::list_repo_branches(&cwd)?,
        },
        WorkspaceOperation::FetchRemote { cwd, remote } => {
            crate::repo::fetch_remote(&cwd, &remote)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::DeleteBranches { cwd, names, force } => {
            WorkspaceResult::BranchDeletions {
                failures: crate::repo::delete_branches(&cwd, &names, force)?,
            }
        }
        WorkspaceOperation::PruneWorktrees { cwd } => {
            crate::repo::prune_worktrees(&cwd)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::RepairWorktrees { cwd, paths } => {
            crate::repo::repair_worktrees(&cwd, &paths)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::InspectCommit { cwd } => WorkspaceResult::CommitSnapshot {
            snapshot: crate::git_commit::inspect(&cwd)?,
        },
        WorkspaceOperation::InspectCheckoutStatus { cwd, base } => {
            WorkspaceResult::CheckoutStatus {
                status: crate::git_commit::checkout_status(&cwd, base.as_deref())?,
            }
        }
        WorkspaceOperation::InspectArchivePreview {
            cwd,
            base,
            eligibility_only,
        } => {
            WorkspaceResult::ArchivePreview {
                preview: if eligibility_only {
                    crate::git_commit::archive_eligibility(&cwd, base.as_deref())?
                } else {
                    crate::git_commit::archive_preview(&cwd, base.as_deref())?
                },
            }
        }
        WorkspaceOperation::InspectReclaimable { cwd } => WorkspaceResult::Reclaimable {
            entries: inspect_reclaimable(&cwd),
        },
        WorkspaceOperation::ReclaimPaths { cwd, paths } => {
            let (reclaimed_bytes, failures) = reclaim_paths(&cwd, &paths);
            WorkspaceResult::Reclaim {
                reclaimed_bytes,
                failures,
            }
        }
        WorkspaceOperation::GenerateCommitMessage {
            cwd,
            include_unstaged,
            invocation,
        } => WorkspaceResult::CommitMessage {
            message: crate::git_commit::generate_message(&cwd, include_unstaged, &invocation)?,
        },
        WorkspaceOperation::GenerateSessionTitle {
            cwd,
            current_title,
            user_request,
            completion,
            invocation,
        } => WorkspaceResult::SessionTitle {
            title: crate::git_commit::generate_session_title(
                &cwd,
                &current_title,
                &user_request,
                &completion,
                &invocation,
            )?,
        },
        WorkspaceOperation::GenerateTerminalCommand {
            cwd,
            request,
            scrollback,
            shell,
            invocation,
        } => WorkspaceResult::TerminalCommand {
            command: crate::shell_command::generate_command(
                &cwd,
                &request,
                scrollback.as_deref(),
                shell.as_deref(),
                &invocation,
            )?,
        },
        WorkspaceOperation::Commit {
            cwd,
            message,
            include_unstaged,
            push,
        } => {
            crate::git_commit::commit(&cwd, &message, include_unstaged)?;
            if push {
                crate::git_commit::push(&cwd)?;
            }
            WorkspaceResult::Ack
        }
        WorkspaceOperation::Push { cwd } => {
            crate::git_commit::push(&cwd)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::PushBase { cwd, base } => WorkspaceResult::PushBase {
            outcome: crate::git_panel::push_base(&cwd, &base)?,
        },
        WorkspaceOperation::SyncBase {
            cwd,
            base,
            strategy,
        } => {
            let (checkout, outcome) = crate::git_panel::sync_base(&cwd, &base, strategy)?;
            WorkspaceResult::SyncBase { checkout, outcome }
        }
        WorkspaceOperation::BasePushState { cwd, base } => WorkspaceResult::BasePushState {
            state: crate::git_panel::base_push_state(&cwd, &base)?,
        },
        WorkspaceOperation::FetchUpstream { cwd, base } => WorkspaceResult::Bool {
            value: crate::git_panel::fetch_upstream(&cwd, &base)?,
        },
        WorkspaceOperation::InspectGitPanel { cwd, base } => WorkspaceResult::GitPanel {
            snapshot: crate::git_panel::inspect(&cwd, base.as_deref())?,
        },
        WorkspaceOperation::InspectTurnLand {
            cwd,
            session_id,
            turn_count,
            base,
        } => WorkspaceResult::Bool {
            value: crate::checkpoint::turn_has_unlanded_commits(
                &cwd,
                session_id,
                turn_count,
                base.as_deref(),
            )?,
        },
        WorkspaceOperation::StageFile { cwd, path } => {
            crate::git_panel::stage(&cwd, &path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::UnstageFile { cwd, path } => {
            crate::git_panel::unstage(&cwd, &path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::DiscardFile { cwd, path } => {
            crate::git_panel::discard(&cwd, &path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::ReadFileAtRef { cwd, path, git_ref } => WorkspaceResult::TextFile {
            content: crate::git_panel::file_at_ref(&cwd, &path, &git_ref)?,
        },
        WorkspaceOperation::IgnoreFile { cwd, path } => {
            crate::git_panel::ignore(&cwd, &path)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::PullUpstream {
            cwd,
            strategy,
            fast_forward_only,
        } => WorkspaceResult::Pull {
            outcome: if fast_forward_only == Some(true) {
                crate::git_panel::pull_clean_behind(&cwd)?
            } else {
                crate::git_panel::pull(&cwd, strategy)?
            },
        },
        WorkspaceOperation::AbortSync { cwd } => {
            crate::git_panel::abort_sync(&cwd)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::Land {
            cwd,
            base,
            strategy,
        } => WorkspaceResult::Land {
            outcome: crate::git_panel::land(&cwd, base.as_deref(), strategy)?,
        },
        WorkspaceOperation::RebaseOnto {
            cwd,
            base,
            onto,
            strategy,
        } => WorkspaceResult::Rebase {
            outcome: crate::git_panel::rebase_onto(&cwd, &base, onto.as_deref(), strategy)?,
        },
        WorkspaceOperation::ListCommits { cwd, skip, limit } => WorkspaceResult::Commits {
            entries: crate::git_panel::commits(&cwd, skip, limit)?,
        },
        WorkspaceOperation::ListBaseCommits {
            cwd,
            base,
            skip,
            limit,
        } => WorkspaceResult::Commits {
            entries: crate::git_panel::base_commits(&cwd, base.as_deref(), skip, limit)?,
        },
        WorkspaceOperation::SearchCommits {
            cwd,
            scope,
            query,
            offset,
        } => {
            let (entries, next_offset) = waku_git::process::with_deadline(
                std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
                || crate::git_panel::search_commits(&cwd, &scope, &query, offset),
            )?;
            WorkspaceResult::CommitSearch {
                entries,
                next_offset,
            }
        }
        WorkspaceOperation::ListUpstreamCommits { cwd, skip, limit } => WorkspaceResult::Commits {
            entries: crate::git_panel::upstream_commits(&cwd, skip, limit)?,
        },
        WorkspaceOperation::ResolveRemoteFile { cwd, path } => WorkspaceResult::RemoteFile {
            file: crate::git_branch::remote_file(&cwd, &path)?,
        },
        WorkspaceOperation::FileDiff { cwd, path, staged } => WorkspaceResult::ReviewDiff {
            data: file_diff(&cwd, &path, staged)?,
        },
        WorkspaceOperation::CommitDiff { cwd, sha } => WorkspaceResult::ReviewDiff {
            data: commit_diff(&cwd, &sha)?,
        },
        WorkspaceOperation::CommitEntry { cwd, sha } => WorkspaceResult::CommitEntry {
            entry: crate::git_panel::commit(&cwd, &sha)?,
        },
        WorkspaceOperation::ReviewQueue { cwd } => WorkspaceResult::ReviewQueue {
            queue: crate::review::queue(&cwd, qa_branch)?,
        },
        WorkspaceOperation::ReviewApprove { cwd, sha } => WorkspaceResult::ReviewQueue {
            queue: crate::review::approve(&cwd, &sha, qa_branch)?,
        },
        WorkspaceOperation::ReviewReject { cwd, sha } => WorkspaceResult::ReviewQueue {
            queue: crate::review::reject(&cwd, &sha, qa_branch)?,
        },
        WorkspaceOperation::ReviewPromote { cwd } => WorkspaceResult::ReviewQueue {
            queue: crate::review::promote(&cwd, qa_branch)?,
        },
        WorkspaceOperation::CaptureTurnStart {
            cwd,
            session_id,
            turn_count,
            history_generation: _,
        } => {
            crate::checkpoint::capture_turn_start(&cwd, session_id, turn_count)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::CaptureTurn {
            cwd,
            session_id,
            turn_count,
            untouched,
            identity: _,
        } => WorkspaceResult::Checkpoint {
            checkpoint: if untouched {
                crate::checkpoint::capture_untouched_turn(&cwd, session_id, turn_count)?
            } else {
                None
            }
            .map_or_else(
                || crate::checkpoint::capture_turn(&cwd, session_id, turn_count),
                Ok,
            )?,
        },
        WorkspaceOperation::CaptureRef { cwd, git_ref } => {
            crate::checkpoint::capture_ref(&cwd, &git_ref)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::CaptureCommittedRef { cwd, git_ref } => {
            crate::checkpoint::capture_committed_ref(&cwd, &git_ref)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::RestoreRef { cwd, git_ref } => {
            crate::checkpoint::restore_ref(&cwd, &git_ref)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::HasRef { cwd, git_ref } => WorkspaceResult::Bool {
            value: crate::checkpoint::has_ref(&cwd, &git_ref),
        },
        WorkspaceOperation::SessionTurnRefs { cwd, session_id } => {
            let mut turn_counts = crate::checkpoint::session_turn_refs(&cwd, session_id)
                .into_iter()
                .collect::<Vec<_>>();
            turn_counts.sort_unstable();
            WorkspaceResult::TurnRefs { turn_counts }
        }
        WorkspaceOperation::DeleteRef { cwd, git_ref } => {
            crate::checkpoint::delete_ref(&cwd, &git_ref)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::DeleteTurnRefsAfter {
            cwd,
            session_id,
            retained_turn_count,
            previous_turn_count,
        } => {
            crate::checkpoint::delete_turn_refs_after(
                &cwd,
                session_id,
                retained_turn_count,
                previous_turn_count,
            )?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::DeleteSessionRefs { cwd, session_id } => {
            crate::checkpoint::delete_all_session_refs(&cwd, session_id)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::CopySessionRefs {
            cwd,
            source_session_id,
            target_session_id,
            through_turn_count,
        } => {
            crate::checkpoint::copy_session_refs(
                &cwd,
                source_session_id,
                target_session_id,
                through_turn_count,
            )?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::ListPullRequests { cwd, head_branch } => {
            WorkspaceResult::PullRequests {
                entries: crate::pull_requests::list(&cwd, &head_branch)?,
            }
        }
        WorkspaceOperation::ResolveGitHubRepo { cwd } => {
            let (repo, availability) = crate::github::resolve_repo(&cwd);
            WorkspaceResult::GitHubRepo { repo, availability }
        }
        WorkspaceOperation::ListGitHubActivity { cwd } => WorkspaceResult::GitHubActivity {
            releases: crate::github::list_releases(&cwd)?,
            runs: crate::github::list_workflow_runs(&cwd)?,
        },
        WorkspaceOperation::GetGitHubRelease { cwd, tag } => WorkspaceResult::GitHubRelease {
            detail: crate::github::release(&cwd, &tag)?,
        },
        WorkspaceOperation::GetGitHubWorkflowRun { cwd, run_id } => {
            WorkspaceResult::GitHubWorkflowRun {
                detail: crate::github::workflow_run(&cwd, run_id)?,
            }
        }
        WorkspaceOperation::ListIssues { cwd, state, query } => WorkspaceResult::Issues {
            entries: crate::issues::list(&cwd, state, query.as_deref())?,
        },
        WorkspaceOperation::GetIssue { cwd, number } => WorkspaceResult::Issue {
            detail: crate::issues::view(&cwd, number)?,
        },
        WorkspaceOperation::ListIssueTemplates { cwd } => {
            let (entries, blank_issues_enabled) = crate::issue_templates::list(&cwd);
            WorkspaceResult::IssueTemplates {
                entries,
                blank_issues_enabled,
            }
        }
        WorkspaceOperation::CreateIssue { cwd, input } => {
            let (number, url) = crate::issues::create(&cwd, &input)?;
            WorkspaceResult::IssueCreated { number, url }
        }
        WorkspaceOperation::ListRepoPullRequests { cwd, state, query } => {
            WorkspaceResult::PullRequests {
                entries: crate::pull_requests::list_for_repo(&cwd, state, query.as_deref())?,
            }
        }
        WorkspaceOperation::GetPullRequest { cwd, number } => WorkspaceResult::PullRequest {
            detail: crate::pull_requests::view(&cwd, number)?,
        },
        WorkspaceOperation::PostWorkItemComment {
            cwd,
            kind,
            number,
            body,
        } => {
            match kind {
                waku_protocol::workspace::WorkItemKind::PullRequest => {
                    crate::pull_requests::comment(&cwd, number, &body)?
                }
                waku_protocol::workspace::WorkItemKind::Issue => {
                    crate::issues::comment(&cwd, number, &body)?
                }
            }
            WorkspaceResult::Ack
        }
        WorkspaceOperation::FetchPullRequestHead {
            cwd,
            number,
            branch,
        } => {
            crate::pull_requests::fetch_head(&cwd, number, &branch)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::ListNotifications {
            all,
            etag,
            if_modified_since,
        } => WorkspaceResult::Notifications {
            poll: crate::notifications::list(etag.as_deref(), if_modified_since.as_deref(), all)?,
        },
        WorkspaceOperation::MarkNotificationRead { thread_id } => {
            crate::notifications::mark_read(&thread_id)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::MarkNotificationDone { thread_id } => {
            crate::notifications::mark_done(&thread_id)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::MarkRepoNotificationsRead { repo } => {
            crate::notifications::mark_repo_read(&repo)?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::MarkAllNotificationsRead => {
            crate::notifications::mark_all_read()?;
            WorkspaceResult::Ack
        }
        WorkspaceOperation::CollectReviewDiff { cwd, source } => WorkspaceResult::ReviewDiff {
            data: collect_review_diff(&cwd, source)?,
        },
        // Resolved and deleted by the daemon, which owns the scratch pool
        // and the session->root-task mapping this function cannot see.
        WorkspaceOperation::InspectTaskScratch { .. }
        | WorkspaceOperation::ReclaimTaskScratch { .. } => {
            bail!("task scratch operations are daemon-owned")
        }
    })
}

fn resolve_workspace_path(root: &Path, relative: &Path) -> anyhow::Result<PathBuf> {
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("workspace path must be a non-empty relative path");
    }
    Ok(root.join(relative))
}

fn list_tree(root: &Path, expanded_paths: &HashSet<PathBuf>) -> Vec<WorkingTreeEntry> {
    fn visit(
        directory: &Path,
        relative_directory: &Path,
        depth: usize,
        expanded_paths: &HashSet<PathBuf>,
        output: &mut Vec<WorkingTreeEntry>,
    ) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        let mut children = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".git" {
                    return None;
                }
                let is_dir = entry.file_type().ok()?.is_dir();
                Some((entry.path(), name, is_dir))
            })
            .collect::<Vec<_>>();
        children.sort_by_key(|(_, name, is_dir)| (!*is_dir, name.to_lowercase()));
        for (absolute_path, name, is_dir) in children {
            let relative_path = relative_directory.join(&name);
            let expanded = is_dir && expanded_paths.contains(&absolute_path);
            output.push(WorkingTreeEntry {
                relative_path: relative_path.to_string_lossy().into_owned(),
                absolute_path: absolute_path.clone(),
                name,
                is_dir,
                expanded,
                depth,
            });
            if expanded {
                visit(
                    &absolute_path,
                    &relative_path,
                    depth + 1,
                    expanded_paths,
                    output,
                );
            }
        }
    }
    let mut output = Vec::new();
    visit(root, Path::new(""), 0, expanded_paths, &mut output);
    output
}

fn list_directory(directory: &Path) -> anyhow::Result<Vec<WorkingTreeEntry>> {
    let mut entries = fs::read_dir(directory)
        .with_context(|| format!("could not read directory {}", directory.display()))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = fs::metadata(entry.path()).ok()?.is_dir();
            Some(WorkingTreeEntry {
                relative_path: name.clone(),
                absolute_path: entry.path(),
                name,
                is_dir,
                expanded: false,
                depth: 0,
            })
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
    Ok(entries)
}

/// The directories under `cwd` that are safe to delete for space:
/// git-ignored — untracked, so never source — and named on the
/// reproducible-output allowlist. `git ls-files` collapses each ignored
/// directory to one `name/` entry at every level, which is how nested
/// `node_modules` roots surface. Anything but a successful listing is an
/// empty set — a non-checkout simply has nothing to reclaim.
fn reclaimable_dirs(cwd: &Path) -> Vec<PathBuf> {
    let output = crate::command_env::search_path_command("git")
        .args([
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ])
        .current_dir(cwd)
        .git_read_output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            // Only directories carry the trailing slash; ignored files
            // never qualify.
            let entry = std::str::from_utf8(entry).ok()?.strip_suffix('/')?;
            let name = Path::new(entry).file_name()?.to_str()?;
            RECLAIMABLE_DIR_NAMES
                .contains(&name)
                .then(|| cwd.join(entry))
        })
        .collect()
}

/// One directory's on-disk size. `DirEntry::metadata` doesn't follow
/// symlinks, so a linked subtree is charged once — the link's own bytes —
/// rather than walked at its target.
pub fn directory_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    total
}

fn inspect_reclaimable(cwd: &Path) -> Vec<ReclaimablePath> {
    reclaimable_dirs(cwd)
        .into_iter()
        .map(|path| ReclaimablePath {
            bytes: directory_size(&path),
            path,
        })
        .collect()
}

/// Delete the reported paths still qualifying under a fresh scan — the
/// client names the set, the daemon re-derives the safe one, and only
/// the intersection goes. Returns the freed bytes with one failure per
/// path the delete could not remove.
fn reclaim_paths(cwd: &Path, paths: &[PathBuf]) -> (u64, Vec<ReclaimFailure>) {
    let allowed: HashSet<PathBuf> = reclaimable_dirs(cwd).into_iter().collect();
    let mut reclaimed_bytes = 0u64;
    let mut failures = Vec::new();
    for path in paths {
        if !allowed.contains(path) {
            continue;
        }
        // A symlink reports `is_dir` false under symlink_metadata and is
        // skipped — `remove_dir_all` never follows it off the worktree.
        if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let bytes = directory_size(path);
        match fs::remove_dir_all(path) {
            Ok(()) => reclaimed_bytes += bytes,
            Err(error) => failures.push(ReclaimFailure {
                path: path.clone(),
                error: error.to_string(),
            }),
        }
    }
    (reclaimed_bytes, failures)
}

/// Directory names whose contents a toolchain reproduces — dependency
/// installs and build output — so deleting one costs a reinstall or a
/// rebuild, never work. The reclaim scan intersects this list with the
/// checkout's git-ignored directories, which is the real safety hinge:
/// a tracked directory with one of these names can never be reported.
const RECLAIMABLE_DIR_NAMES: [&str; 19] = [
    "node_modules",
    "target",
    ".expo",
    ".next",
    ".turbo",
    "dist",
    "build",
    "out",
    "coverage",
    ".venv",
    "venv",
    "__pycache__",
    "Pods",
    "DerivedData",
    ".build",
    ".gradle",
    ".goddard-cache",
    ".waku-cache",
    "graft",
];

/// Directory names a picker walk never descends into, beyond the hidden
/// `.`-prefixed trees: dependency and build output (the same exclusions as
/// the composer file walk) plus the platform home directories that are
/// effectively never project roots.
const DIRECTORY_SEARCH_SKIP: [&str; 13] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "__pycache__",
    "Library",
    "Applications",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

/// Directories under `roots` a picker can offer. A root nested inside
/// another contributes nothing new and is skipped. Results carry their
/// depth and repo-ness so the caller's ordering — repositories first, then
/// shallow paths — needs no second filesystem pass; `max_depth` bounds both
/// the work and any symlink cycle, `cap` the result size.
fn search_directories(roots: &[PathBuf], max_depth: usize, cap: usize) -> Vec<PathBuf> {
    fn visit(
        directory: &Path,
        depth: usize,
        max_depth: usize,
        found: &mut Vec<(bool, usize, PathBuf)>,
        cap: usize,
    ) {
        if depth > max_depth || found.len() >= cap {
            return;
        }
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            if found.len() >= cap {
                break;
            }
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.starts_with('.') || DIRECTORY_SEARCH_SKIP.contains(&name) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() && !file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            // Follow directory symlinks. The depth cap bounds linked cycles.
            if file_type.is_symlink()
                && !fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir())
            {
                continue;
            }
            let is_repo = path.join(".git").exists();
            found.push((is_repo, depth, path.clone()));
            visit(&path, depth + 1, max_depth, found, cap);
        }
    }

    let mut roots = roots.to_vec();
    roots.sort();
    roots.dedup();
    let mut walked: Vec<PathBuf> = Vec::new();
    let mut found: Vec<(bool, usize, PathBuf)> = Vec::new();
    for root in roots {
        if found.len() >= cap {
            break;
        }
        // Overlapping roots in a filesystem tree always nest, so a prior
        // root containing this one would list the same directories twice.
        if walked.iter().any(|covered| root.starts_with(covered)) {
            continue;
        }
        if fs::metadata(&root).is_ok_and(|metadata| metadata.is_dir()) {
            visit(&root, 1, max_depth, &mut found, cap);
            walked.push(root);
        }
    }
    found.sort_by(|a, b| (!a.0, a.1, &a.2).cmp(&(!b.0, b.1, &b.2)));
    found.truncate(cap);
    found.into_iter().map(|(_, _, path)| path).collect()
}

#[derive(Clone, Debug)]
struct DiffRange {
    from: String,
    to: String,
}

fn collect_review_diff(cwd: &Path, source: ReviewDiffSource) -> anyhow::Result<ReviewDiffData> {
    waku_git::process::with_deadline(
        std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
        || collect_review_diff_inner(cwd, source),
    )
}

fn collect_review_diff_inner(
    cwd: &Path,
    source: ReviewDiffSource,
) -> anyhow::Result<ReviewDiffData> {
    ensure_repository(cwd)?;
    let range = resolve_diff_range(cwd, source)?;
    review_range(cwd, source, &range)
}

/// The Git panel's per-file hover preview: the file's staged (`--cached`) or
/// unstaged diff, capped the same way `collect_review_diff` caps its patch.
/// An unstaged path with no index entry is an untracked file and diffs as a
/// new file through `--no-index`.
fn file_diff(cwd: &Path, path: &str, staged: bool) -> anyhow::Result<ReviewDiffData> {
    waku_git::process::with_deadline(
        std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
        || file_diff_inner(cwd, path, staged),
    )
}

fn file_diff_inner(cwd: &Path, path: &str, staged: bool) -> anyhow::Result<ReviewDiffData> {
    let root = crate::git_panel::file_root(cwd, path)?;
    let cwd = root.as_path();
    let source = if staged {
        ReviewDiffSource::Staged
    } else {
        ReviewDiffSource::Unstaged
    };
    let tracked =
        staged || !git(cwd, ["--literal-pathspecs", "ls-files", "-z", "--", path])?.is_empty();
    // Tracked: `git diff [--cached] -- path`. Untracked: the file versus
    // `/dev/null`, which `diff --no-index` reports as a new-file patch.
    let diff_args = |mode: &'static str| -> Vec<&str> {
        if tracked {
            let mut args = vec![mode];
            if staged {
                args.push("--cached");
            }
            args.extend(["--", path]);
            args
        } else {
            vec![mode, "--no-index", "/dev/null", path]
        }
    };
    let numstat = file_diff_output(
        cwd,
        &diff_args("--numstat"),
        !tracked,
        waku_git::process::MAX_METADATA_BYTES,
    )?;
    bounded_review_diff(source, numstat, |mode| {
        file_diff_output(cwd, &diff_args(mode), !tracked, MAX_HYDRATED_PATCH_BYTES)
    })
}

/// One commit's diff for the Git panel's modal: the commit against its first
/// parent, or the empty tree for a root commit. A merge reads as the delta
/// the merge brought in.
fn commit_diff(cwd: &Path, sha: &str) -> anyhow::Result<ReviewDiffData> {
    waku_git::process::with_deadline(
        std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
        || commit_diff_inner(cwd, sha),
    )
}

fn commit_diff_inner(cwd: &Path, sha: &str) -> anyhow::Result<ReviewDiffData> {
    ensure_repository(cwd)?;
    let to = resolve(cwd, sha).ok_or_else(|| anyhow!("unknown commit {sha}"))?;
    let from = resolve(cwd, &format!("{sha}^")).unwrap_or_else(|| EMPTY_TREE.to_owned());
    review_range(cwd, ReviewDiffSource::Commit, &DiffRange { from, to })
}

fn review_range(
    cwd: &Path,
    source: ReviewDiffSource,
    range: &DiffRange,
) -> anyhow::Result<ReviewDiffData> {
    let numstat = diff_output(
        cwd,
        source,
        range,
        "--numstat",
        waku_git::process::MAX_METADATA_BYTES,
    )?;
    bounded_review_diff(source, numstat, |mode| {
        diff_output(cwd, source, range, mode, MAX_HYDRATED_PATCH_BYTES)
    })
}

/// Retry only a size-limited read. Both successful forms contain every
/// changed hunk; `complete_context=false` never means an arbitrary prefix.
fn bounded_review_diff(
    source: ReviewDiffSource,
    numstat: String,
    mut patch: impl FnMut(&'static str) -> anyhow::Result<String>,
) -> anyhow::Result<ReviewDiffData> {
    let mut data = ReviewDiffData {
        source,
        numstat,
        patch: String::new(),
        complete_context: true,
    };
    match patch("--unified=2147483647") {
        Ok(hydrated) => {
            data.patch = hydrated;
            if review_diff_fits_wire(&data, MAX_REVIEW_WIRE_BYTES) {
                return Ok(data);
            }
            // Release full context before launching the fallback command.
            data.patch = String::new();
        }
        Err(error)
            if error
                .downcast_ref::<waku_git::process::CaptureError>()
                .is_some_and(|error| {
                    matches!(
                        error,
                        waku_git::process::CaptureError::OutputLimit {
                            stream: "stdout",
                            ..
                        }
                    )
                }) =>
        {
            ()
        }
        Err(error) => return Err(error),
    }
    data.complete_context = false;
    data.patch =
        patch("--unified=3").context("Git diff is too large to preview or could not be read")?;
    if !review_diff_fits_wire(&data, MAX_REVIEW_WIRE_BYTES) {
        bail!("Git diff is too large to preview; open individual changed files");
    }
    Ok(data)
}

fn review_diff_fits_wire(data: &ReviewDiffData, maximum_bytes: usize) -> bool {
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(std::io::Error::other(
                    "Git diff exceeds the response size limit",
                ));
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // Count serialization without retaining a second complete copy of it.
    serde_json::to_writer(Budget(maximum_bytes), data).is_ok()
}

// Review clients resolve a/ and b/ paths against the checkout root.
// Keep that contract independent of the user's Git display settings.
const REVIEW_DIFF_ARGS: &[&str] = &[
    "--literal-pathspecs",
    "-c",
    "core.quotePath=false",
    "diff",
    "--no-ext-diff",
    "--no-color",
    "--no-relative",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// `git diff` output for a single path. `no_index` runs the
/// `/dev/null`-vs-file form, where exit status 1 still means success (the
/// files differed).
fn file_diff_output(
    cwd: &Path,
    args: &[&str],
    no_index: bool,
    maximum_bytes: usize,
) -> anyhow::Result<String> {
    let output = waku_git::process::read_until(
        crate::command_env::search_path_command("git")
            .label("git:diff")
            .args(REVIEW_DIFF_ARGS)
            .args(args)
            .current_dir(cwd),
        std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
        maximum_bytes,
    )
    .context("failed to generate Git diff")?;
    if output.status.success() || (no_index && output.status.code() == Some(1)) {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn resolve_diff_range(cwd: &Path, source: ReviewDiffSource) -> anyhow::Result<DiffRange> {
    let head = resolve(cwd, "HEAD").unwrap_or_else(|| EMPTY_TREE.to_owned());
    Ok(match source {
        ReviewDiffSource::LastTurn {
            session_id,
            turn_count,
            ..
        } => {
            if turn_count == 0 {
                bail!("the first checkpoint is a baseline, not a completed turn");
            }
            let diff_base_ref = crate::checkpoint::turn_diff_base_ref(session_id, turn_count);
            let start_ref = crate::checkpoint::turn_start_ref(session_id, turn_count);
            let legacy_ref = crate::checkpoint::checkpoint_ref(session_id, turn_count - 1);
            let to_ref = crate::checkpoint::checkpoint_ref(session_id, turn_count);
            DiffRange {
                from: resolve(cwd, &diff_base_ref)
                    .or_else(|| resolve(cwd, &start_ref))
                    .or_else(|| resolve(cwd, &legacy_ref))
                    .ok_or_else(|| anyhow!("the turn's starting checkpoint is unavailable"))?,
                to: resolve(cwd, &to_ref)
                    .ok_or_else(|| anyhow!("the turn's ending checkpoint is unavailable"))?,
            }
        }
        ReviewDiffSource::Uncommitted => DiffRange {
            from: head,
            to: crate::checkpoint::capture_worktree_commit(cwd)?,
        },
        ReviewDiffSource::Unstaged => DiffRange {
            from: index_tree(cwd)?,
            to: crate::checkpoint::capture_worktree_commit(cwd)?,
        },
        ReviewDiffSource::Staged => DiffRange {
            from: head,
            to: index_tree(cwd)?,
        },
        ReviewDiffSource::Committed => DiffRange {
            from: branch_base(cwd)?,
            to: head,
        },
        ReviewDiffSource::Branch => DiffRange {
            from: branch_base(cwd)?,
            to: crate::checkpoint::capture_worktree_commit(cwd)?,
        },
        ReviewDiffSource::Commit => {
            bail!("commit diffs are collected by the CommitDiff operation")
        }
    })
}

fn branch_base(cwd: &Path) -> anyhow::Result<String> {
    let Some(snapshot) = crate::git_branch::inspect_metadata(cwd)? else {
        bail!("the workspace is not a Git repository");
    };
    let Some(head) = resolve(cwd, "HEAD") else {
        return Ok(EMPTY_TREE.to_owned());
    };
    let current = snapshot.current.as_deref();
    let default_branch = snapshot
        .default_branch
        .filter(|branch| current != Some(branch.as_str()))
        .or_else(|| {
            ["main", "master"]
                .into_iter()
                .find(|candidate| {
                    current != Some(*candidate)
                        && snapshot
                            .branches
                            .iter()
                            .any(|branch| branch.name == *candidate)
                })
                .map(str::to_owned)
        });
    let Some(default_branch) = default_branch else {
        return Ok(head);
    };
    let output = git(cwd, ["merge-base", "HEAD", default_branch.as_str()])?;
    let base = output.trim();
    Ok(if base.is_empty() {
        head
    } else {
        base.to_owned()
    })
}

fn index_tree(cwd: &Path) -> anyhow::Result<String> {
    let output = crate::command_env::search_path_command("git")
        .args(["write-tree"])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to snapshot the Git index")?;
    if output.status.success() {
        let tree = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !tree.is_empty() {
            return Ok(tree);
        }
    }
    if resolve(cwd, "HEAD").is_none() {
        Ok(EMPTY_TREE.to_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn diff_output(
    cwd: &Path,
    source: ReviewDiffSource,
    range: &DiffRange,
    mode: &str,
    maximum_bytes: usize,
) -> anyhow::Result<String> {
    // A commit records the whole index even from a nested project. Other
    // review sources still follow the task's workspace and checkpoint scope.
    let scoped = !matches!(source, ReviewDiffSource::Staged | ReviewDiffSource::Commit);
    let output = waku_git::process::read_until(
        crate::command_env::search_path_command("git")
            .label("git:diff")
            .args(REVIEW_DIFF_ARGS)
            .arg(mode)
            .arg("--no-renames")
            .arg(&range.from)
            .arg(&range.to)
            .arg("--")
            .args(scoped.then_some("."))
            .current_dir(cwd),
        std::time::Instant::now() + waku_git::process::READ_TIMEOUT,
        maximum_bytes,
    )
    .context("failed to generate Git diff")?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn ensure_repository(cwd: &Path) -> anyhow::Result<()> {
    let output = crate::command_env::search_path_command("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to inspect Git workspace")?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("the workspace is not a Git repository")
    }
}

fn resolve(cwd: &Path, revision: &str) -> Option<String> {
    let output = crate::command_env::search_path_command("git")
        .args(["rev-parse", "--verify", &format!("{revision}^{{commit}}")])
        .current_dir(cwd)
        .git_read_output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn git<I, S>(cwd: &Path, args: I) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = crate::command_env::search_path_command("git")
        .args(args)
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn command_error(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.is_empty() {
        format!("git exited with {}", output.status)
    } else {
        stderr
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use uuid::Uuid;

    #[test]
    fn review_diff_falls_back_only_for_complete_output_overflow() {
        let mut modes = Vec::new();
        let data = bounded_review_diff(ReviewDiffSource::Staged, "1\t0\tfile\n".into(), |mode| {
            modes.push(mode);
            if mode == "--unified=2147483647" {
                Err(waku_git::process::CaptureError::OutputLimit {
                    stream: "stdout",
                    limit: MAX_HYDRATED_PATCH_BYTES,
                }
                .into())
            } else {
                Ok("complete compact patch".into())
            }
        })
        .unwrap();
        assert_eq!(modes, ["--unified=2147483647", "--unified=3"]);
        assert_eq!(data.patch, "complete compact patch");
        assert_eq!(data.numstat, "1\t0\tfile\n");
        assert!(!data.complete_context);

        let mut calls = 0;
        let error = bounded_review_diff(ReviewDiffSource::Staged, String::new(), |_| {
            calls += 1;
            Err(waku_git::process::CaptureError::Deadline.into())
        })
        .unwrap_err();
        assert!(
            error
                .downcast_ref::<waku_git::process::CaptureError>()
                .is_some()
        );
        assert_eq!(calls, 1, "timeouts must not restart Git");
    }

    #[test]
    fn review_diff_rejects_oversized_compact_output_and_counts_json_escaping() {
        let mut calls = 0;
        assert!(
            bounded_review_diff(ReviewDiffSource::Staged, String::new(), |_| {
                calls += 1;
                Err(waku_git::process::CaptureError::OutputLimit {
                    stream: "stdout",
                    limit: MAX_HYDRATED_PATCH_BYTES,
                }
                .into())
            })
            .is_err()
        );
        assert_eq!(calls, 2);

        let data = ReviewDiffData {
            source: ReviewDiffSource::Staged,
            numstat: "1\t0\tfile\n".into(),
            patch: "\"\u{0}\n\\".into(),
            complete_context: true,
        };
        let serialized = serde_json::to_vec(&data).unwrap();
        assert!(review_diff_fits_wire(&data, serialized.len()));
        assert!(!review_diff_fits_wire(&data, serialized.len() - 1));
    }

    fn git_ok(cwd: &Path, args: &[&str]) {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", command_error(&output));
    }

    fn repository() -> PathBuf {
        let root = std::env::temp_dir().join(format!("waku-workspace-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        git_ok(&root, &["init", "-b", "main"]);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn baseline() {}\n").unwrap();
        git_ok(&root, &["add", "."]);
        git_ok(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "baseline",
            ],
        );
        root
    }

    fn collect(root: &Path, source: ReviewDiffSource) -> ReviewDiffData {
        let WorkspaceResult::ReviewDiff { data } = execute(
            WorkspaceOperation::CollectReviewDiff {
                cwd: root.to_path_buf(),
                source,
            },
            "qa",
        )
        .unwrap() else {
            panic!("unexpected workspace response")
        };
        data
    }

    fn numstat_summary(numstat: &str) -> (usize, u64, u64) {
        let mut files = 0;
        let mut additions = 0;
        let mut deletions = 0;
        for line in numstat.lines().filter(|line| !line.is_empty()) {
            let mut fields = line.splitn(3, '\t');
            additions += fields
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            deletions += fields
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            assert!(fields.next().is_some(), "numstat row is missing its path");
            files += 1;
        }
        (files, additions, deletions)
    }

    #[test]
    fn worktree_picker_skips_status_while_legacy_requests_keep_it() {
        let root = repository();
        let linked = root.with_extension("linked");
        git_ok(
            &root,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        fs::write(linked.join("dirty.txt"), "dirty\n").unwrap();

        for skip_status in [false, true] {
            let mut request = serde_json::json!({"type": "listWorktrees", "cwd": linked});
            if skip_status {
                request["skip_status"] = serde_json::json!(true);
            }
            let operation = serde_json::from_value(request).unwrap();
            let WorkspaceResult::RepoWorktrees {
                entries: Some(entries),
            } = execute(operation, "qa").unwrap()
            else {
                panic!("expected worktrees");
            };
            assert_eq!(entries.len(), 2);
            assert!(entries[0].is_main);
            let checkout = &entries[1];
            assert!(!checkout.is_main);
            assert_eq!(checkout.path, dunce::canonicalize(&linked).unwrap());
            assert!(
                checkout.branch.is_none(),
                "detached worktrees remain selectable"
            );
            assert_eq!(checkout.head, entries[0].head);
            assert_eq!(checkout.dirty_files, (!skip_status).then_some(1));
            assert_eq!(checkout.last_commit_at.is_some(), !skip_status);
        }

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(linked).unwrap();
    }

    #[test]
    fn directory_browser_lists_an_arbitrary_daemon_directory() {
        let directory =
            std::env::temp_dir().join(format!("waku-directory-browser-{}", Uuid::new_v4()));
        fs::create_dir_all(directory.join("folder")).unwrap();
        fs::create_dir_all(directory.join(".git")).unwrap();
        fs::write(directory.join("notes.txt"), "notes").unwrap();

        let WorkspaceResult::Directory {
            path,
            parent,
            entries,
            ..
        } = execute(
            WorkspaceOperation::BrowseDirectory {
                path: Some(directory.clone()),
            },
            "qa",
        )
        .unwrap()
        else {
            panic!("unexpected workspace response")
        };

        assert_eq!(path, dunce::canonicalize(&directory).unwrap());
        assert_eq!(parent, path.parent().map(Path::to_owned));
        assert_eq!(
            entries
                .iter()
                .map(|entry| (&*entry.name, entry.is_dir))
                .collect::<Vec<_>>(),
            [(".git", true), ("folder", true), ("notes.txt", false)]
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn file_reader_keeps_the_complete_disk_content() {
        let root = std::env::temp_dir().join(format!("waku-editor-file-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let content = "line\n".repeat(10_000);
        fs::write(root.join("large.txt"), &content).unwrap();

        let WorkspaceResult::TextFile { content: restored } = execute(
            WorkspaceOperation::ReadTextFile {
                root: root.clone(),
                relative_path: PathBuf::from("large.txt"),
            },
            "qa",
        )
        .unwrap() else {
            panic!("unexpected workspace response")
        };
        assert_eq!(restored, content);
        assert!(
            execute(
                WorkspaceOperation::ReadTextFile {
                    root: root.clone(),
                    relative_path: PathBuf::from("missing.txt"),
                },
                "qa",
            )
            .is_err()
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn review_paths_stay_root_relative_with_custom_git_diff_settings() {
        let root = repository();
        let nested = root.join("src");
        fs::write(nested.join("lib.rs"), "fn changed() {}\n").unwrap();
        fs::write(nested.join("new.rs"), "fn added() {}\n").unwrap();
        git_ok(&root, &["add", "src/lib.rs"]);
        git_ok(&root, &["config", "diff.relative", "true"]);
        for setting in ["diff.noprefix", "diff.mnemonicPrefix"] {
            git_ok(&root, &["config", setting, "true"]);
            for data in [
                commit_diff(&nested, "HEAD").unwrap(),
                collect(&nested, ReviewDiffSource::Staged),
                file_diff(&nested, "src/lib.rs", true).unwrap(),
            ] {
                assert!(
                    data.patch
                        .starts_with("diff --git a/src/lib.rs b/src/lib.rs\n"),
                    "{}",
                    data.patch
                );
                assert!(data.numstat.contains("src/lib.rs"));
            }
            let added = file_diff(&nested, "src/new.rs", false).unwrap();
            assert!(added.patch.contains("+++ b/src/new.rs\n"));
            git_ok(&root, &["config", "--unset", setting]);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_review_includes_the_whole_index_but_keeps_worktree_scope() {
        let root = repository();
        let nested = root.join("src");
        fs::write(root.join("outside.txt"), "staged outside\n").unwrap();
        git_ok(&root, &["add", "outside.txt"]);
        git_ok(&root, &["config", "diff.relative", "true"]);
        let staged = collect(&nested, ReviewDiffSource::Staged);
        assert!(staged.patch.contains("+staged outside"));
        assert!(staged.numstat.contains("outside.txt"));
        fs::write(root.join("outside.txt"), "later edit\n").unwrap();
        fs::write(nested.join("lib.rs"), "inside edit\n").unwrap();
        let local = collect(&nested, ReviewDiffSource::Uncommitted);
        assert!(local.patch.contains("+inside edit"));
        assert!(!local.patch.contains("outside.txt"));
        assert!(!local.numstat.contains("outside.txt"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn source_modes_compare_consistent_git_snapshots() {
        let root = repository();
        git_ok(&root, &["switch", "-c", "feature"]);
        fs::write(root.join("src/lib.rs"), "fn committed() {}\n").unwrap();
        git_ok(&root, &["add", "src/lib.rs"]);
        git_ok(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "feature",
            ],
        );
        fs::write(
            root.join("src/lib.rs"),
            "fn committed() {}\nfn staged() {}\n",
        )
        .unwrap();
        git_ok(&root, &["add", "src/lib.rs"]);
        fs::write(
            root.join("src/lib.rs"),
            "fn committed() {}\nfn staged() {}\nfn unstaged() {}\n",
        )
        .unwrap();
        fs::write(root.join("new file.txt"), "untracked\n").unwrap();

        let committed = collect(&root, ReviewDiffSource::Committed);
        let staged = collect(&root, ReviewDiffSource::Staged);
        let unstaged = collect(&root, ReviewDiffSource::Unstaged);
        let uncommitted = collect(&root, ReviewDiffSource::Uncommitted);
        let branch = collect(&root, ReviewDiffSource::Branch);

        assert_eq!(numstat_summary(&committed.numstat), (1, 1, 1));
        assert_eq!(numstat_summary(&staged.numstat), (1, 1, 0));
        assert_eq!(
            numstat_summary(&unstaged.numstat),
            (2, 2, 0),
            "unstaged includes untracked files"
        );
        assert_eq!(numstat_summary(&uncommitted.numstat), (2, 3, 0));
        assert_eq!(numstat_summary(&branch.numstat), (2, 4, 1));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn last_turn_uses_captured_checkpoints_not_the_live_worktree() {
        let root = repository();
        let session_id = Uuid::new_v4();
        crate::checkpoint::capture_turn(&root, session_id, 0).unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "fn baseline() {}\nfn from_turn() {}\n",
        )
        .unwrap();
        crate::checkpoint::capture_turn(&root, session_id, 1).unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "fn baseline() {}\nfn from_turn() {}\nfn after_turn() {}\n",
        )
        .unwrap();

        let data = collect(
            &root,
            ReviewDiffSource::LastTurn {
                session_id,
                turn_id: Uuid::new_v4(),
                turn_count: 1,
            },
        );
        assert_eq!(numstat_summary(&data.numstat), (1, 1, 0));
        assert!(data.patch.contains("from_turn"));
        assert!(!data.patch.contains("after_turn"));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn last_turn_review_uses_the_branch_aware_diff_base() {
        let root = repository();
        git_ok(&root, &["switch", "-c", "feature"]);
        fs::write(root.join("feature-only.rs"), "fn feature() {}\n").unwrap();
        git_ok(&root, &["add", "feature-only.rs"]);
        git_ok(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "feature baseline",
            ],
        );
        git_ok(&root, &["switch", "main"]);
        fs::write(root.join("main-only.rs"), "fn main_only() {}\n").unwrap();
        git_ok(&root, &["add", "main-only.rs"]);
        git_ok(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "main baseline",
            ],
        );

        let session_id = Uuid::new_v4();
        crate::checkpoint::capture_turn_start(&root, session_id, 1).unwrap();
        git_ok(&root, &["switch", "feature"]);
        fs::write(
            root.join("src/lib.rs"),
            "fn baseline() {}\nfn from_turn() {}\n",
        )
        .unwrap();
        crate::checkpoint::capture_turn(&root, session_id, 1).unwrap();

        let data = collect(
            &root,
            ReviewDiffSource::LastTurn {
                session_id,
                turn_id: Uuid::new_v4(),
                turn_count: 1,
            },
        );
        assert_eq!(numstat_summary(&data.numstat), (1, 1, 0));
        assert!(data.numstat.ends_with("\tsrc/lib.rs\n"));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn reclaim_reports_and_deletes_only_ignored_allowlisted_directories() {
        let root = repository();
        fs::write(
            root.join(".gitignore"),
            "node_modules/\ntarget/\ntemp/\nscratch.txt\n",
        )
        .unwrap();
        git_ok(&root, &["add", ".gitignore"]);
        git_ok(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "ignore rules",
            ],
        );
        // A tracked `build/` stays off the list even though the name is
        // allowlisted — the ignored gate is the safety hinge.
        fs::write(root.join("build.rs"), "fn main() {}\n").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/tool.rs"), "fn tool() {}\n").unwrap();
        git_ok(&root, &["add", "build.rs", "build/tool.rs"]);
        fs::create_dir_all(root.join("node_modules/dep")).unwrap();
        fs::write(root.join("node_modules/dep/index.js"), "x".repeat(100)).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/app"), "y".repeat(50)).unwrap();
        fs::create_dir_all(root.join("temp")).unwrap();
        fs::write(root.join("temp/scratch.txt"), "z").unwrap();

        let WorkspaceResult::Reclaimable { entries } = execute(
            WorkspaceOperation::InspectReclaimable { cwd: root.clone() },
            "qa",
        )
        .unwrap() else {
            panic!("unexpected workspace response")
        };
        let mut names = entries
            .iter()
            .map(|entry| {
                entry
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["node_modules", "target"]);
        let node = entries
            .iter()
            .find(|entry| entry.path.ends_with("node_modules"))
            .unwrap();
        assert!(node.bytes >= 100);

        // A tracked path smuggled into the request is skipped, not
        // deleted — the daemon re-derives the safe set.
        let mut paths = entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        paths.push(root.join("build"));
        paths.push(root.join("src"));
        let WorkspaceResult::Reclaim {
            reclaimed_bytes,
            failures,
        } = execute(
            WorkspaceOperation::ReclaimPaths {
                cwd: root.clone(),
                paths,
            },
            "qa",
        )
        .unwrap()
        else {
            panic!("unexpected workspace response")
        };
        assert!(failures.is_empty());
        assert!(reclaimed_bytes >= 150);
        assert!(!root.join("node_modules").exists());
        assert!(!root.join("target").exists());
        assert!(root.join("build/tool.rs").exists());
        assert!(root.join("temp/scratch.txt").exists());
        assert!(root.join("src/lib.rs").exists());
        fs::remove_dir_all(root).ok();
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    #[test]
    fn employee_references_prefer_worktree_and_fall_back_after_removal() {
        let root = std::env::temp_dir().join(format!("reference-context-{}", uuid::Uuid::new_v4()));
        let project_root = root.join("project");
        let worktree = root.join("employee");
        for directory in [&project_root, &worktree] {
            fs::create_dir_all(directory.join("src")).unwrap();
            fs::write(directory.join("src/x.rs"), "test").unwrap();
        }
        let context = waku_protocol::model::ReferenceContext {
            project_root: project_root.clone(),
            worktree: Some(worktree.clone()),
        };
        assert_eq!(reference_workspace(&context), worktree);
        assert_eq!(
            reference_file(&context, Path::new("src/x.rs")),
            worktree.join("src/x.rs")
        );
        // An absolute citation to the primary checkout still prefers the employee's copy.
        assert_eq!(
            reference_file(&context, &project_root.join("src/x.rs")),
            worktree.join("src/x.rs")
        );
        let boss_repo = root.join("boss");
        fs::create_dir_all(boss_repo.join("src")).unwrap();
        let initialized = crate::command_env::search_path_command("git")
            .args(["init", "-q"])
            .current_dir(&boss_repo)
            .status()
            .unwrap();
        assert!(initialized.success());
        fs::write(boss_repo.join("src/x.rs"), "boss").unwrap();
        assert_eq!(
            reference_file(&context, &boss_repo.join("src/x.rs")),
            worktree.join("src/x.rs")
        );
        let external = root.join("outside.rs");
        fs::write(&external, "external").unwrap();
        assert_eq!(reference_file(&context, &external), external);
        fs::remove_dir_all(&worktree).unwrap();
        assert_eq!(reference_workspace(&context), project_root);
        assert_eq!(
            reference_file(&context, Path::new("src/x.rs")),
            project_root.join("src/x.rs")
        );
        assert_eq!(
            reference_file(&context, &worktree.join("src/x.rs")),
            project_root.join("src/x.rs")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
