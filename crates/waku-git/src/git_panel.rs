//! The Git panel's working-tree reads and mutations.
//!
//! Everything here runs on the daemon host inside a workspace request; the
//! panel's render path only ever sees the returned snapshots.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};

use waku_protocol::git::{
    BasePushState, CommitEntry, GitFileChange, GitPanelSnapshot, LandOutcome, LandTarget,
    PullOutcome, PullStrategy, PushBaseOutcome, RebaseOutcome, SyncInProgress, UpstreamStatus,
};

use waku_protocol::workspace::CommitSearchScope;

use crate::git_branch::remote_url;
use crate::git_commit::{
    CapturedOutput, command_error, ensure_repository, git_capture, git_capture_exact,
    git_optional_stdout, git_stdout, git_success, push_target, remote_for_branch, upstream,
};

/// The panel's one-shot state read. `Ok(None)` outside a work tree. `base`
/// is the session's recorded base branch, forwarded to [`land_base`] for the
/// land target.
pub fn inspect(cwd: &Path, base: Option<&str>) -> anyhow::Result<Option<GitPanelSnapshot>> {
    if !git_optional_stdout(cwd, &["rev-parse", "--is-inside-work-tree"])?
        .is_some_and(|answer| answer == "true")
    {
        return Ok(None);
    }
    let branch = git_optional_stdout(cwd, &["branch", "--show-current"])?
        .filter(|branch| !branch.is_empty())
        .or_else(|| {
            git_optional_stdout(cwd, &["rev-parse", "--short", "HEAD"])
                .ok()
                .flatten()
        })
        .unwrap_or_else(|| "HEAD".to_owned());
    let upstream_status = upstream(cwd)?.map(|name| {
        let (ahead, behind) = ahead_behind(cwd, &name).unwrap_or((0, 0));
        UpstreamStatus {
            name,
            ahead,
            behind,
        }
    });
    // Mirrors `git_commit::inspect`: commits the push target lacks, or a
    // remote to publish to when the branch has no upstream yet.
    let can_push = push_target(cwd, &branch)?
        .and_then(|target| {
            git_optional_stdout(cwd, &["rev-list", "--count", &format!("{target}..HEAD")])
                .ok()
                .flatten()
        })
        .and_then(|count| count.parse::<u64>().ok())
        .is_some_and(|count| count > 0)
        || (upstream_status.is_none() && remote_for_branch(cwd, &branch)?.is_some());

    let status = git_stdout(
        cwd,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let staged_numstat = numstat_map(
        cwd,
        &["diff", "--no-relative", "--cached", "--numstat", "-z", "--"],
    )?;
    let unstaged_numstat = numstat_map(cwd, &["diff", "--no-relative", "--numstat", "-z", "--"])?;

    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut fields = status.split('\0').filter(|field| !field.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let x = field.as_bytes()[0] as char;
        let y = field.as_bytes()[1] as char;
        let path = field[3..].to_owned();
        // Renames and copies carry a second NUL-separated path: the source.
        if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            fields.next();
        }
        if x != ' ' && x != '?' {
            let (additions, deletions) = staged_numstat.get(&path).copied().unwrap_or((0, 0));
            staged.push(GitFileChange {
                path: path.clone(),
                status: x.to_string(),
                additions,
                deletions,
                untracked: false,
            });
        }
        if x == '?' {
            unstaged.push(GitFileChange {
                path,
                status: "??".to_owned(),
                additions: 0,
                deletions: 0,
                untracked: true,
            });
        } else if y != ' ' {
            let (additions, deletions) = unstaged_numstat.get(&path).copied().unwrap_or((0, 0));
            unstaged.push(GitFileChange {
                path,
                status: y.to_string(),
                additions,
                deletions,
                untracked: false,
            });
        }
    }
    let base_branch = land_base(cwd, base)?;
    // Where the log's base lane starts: the commit HEAD shares with the
    // branch Land targets. `None` when no base resolves — the panel then
    // draws every commit on the worktree lane.
    let merge_base = base_branch.as_deref().and_then(|branch| {
        git_optional_stdout(cwd, &["merge-base", "HEAD", branch])
            .ok()
            .flatten()
            .filter(|sha| !sha.is_empty())
    });
    let land_target = match base_branch {
        Some(branch) => land_target_on_base(cwd, branch)?,
        None => None,
    };
    Ok(Some(GitPanelSnapshot {
        branch,
        head: git_optional_stdout(cwd, &["rev-parse", "--verify", "HEAD"])?,
        staged_revision: Some(staged_revision(cwd)?),
        origin_url: remote_url(cwd, "origin")?,
        upstream: upstream_status,
        can_push,
        merge_base,
        land_target,
        staged,
        unstaged,
    }))
}

fn staged_revision(cwd: &Path) -> anyhow::Result<String> {
    // Raw cached diff records include modes, full object IDs, and paths.
    // Hash the complete byte stream without reading file contents or changing the index.
    let output = git_capture_exact(
        cwd,
        &[
            "diff",
            "--no-relative",
            "--cached",
            "--raw",
            "--no-abbrev",
            "-z",
            "--",
        ],
    )?;
    if !output.status.success() {
        bail!(
            "could not inspect staged changes: {}",
            command_error(&output)
        );
    }
    let mut revision = DefaultHasher::new();
    output.stdout.hash(&mut revision);
    Ok(format!("{:016x}", revision.finish()))
}

/// Porcelain status reports repository-relative paths even for a project
/// opened in a subdirectory. Use the same root for previews and file actions.
pub fn file_root(cwd: &Path, path: &str) -> anyhow::Result<PathBuf> {
    if path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        bail!("expected a repository-relative file path");
    }
    crate::git_branch::repository_root(cwd)?.context("could not find the Git checkout")
}

/// `git add` the whole file. A tracked path beneath an ignored directory goes
/// through `add -u`: plain `add` rejects any explicit pathspec under an
/// ignored directory even though ignore rules don't apply to tracked files,
/// while the update path stages them without consulting the excludes.
pub fn stage(cwd: &Path, path: &str) -> anyhow::Result<()> {
    let root = file_root(cwd, path)?;
    let cwd = root.as_path();
    let tracked = git_capture(
        cwd,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--error-unmatch",
            "--",
            path,
        ],
    )?
    .status
    .success();
    if tracked {
        git_success(cwd, &["--literal-pathspecs", "add", "-u", "--", path])?;
    } else {
        git_success(cwd, &["--literal-pathspecs", "add", "--", path])?;
    }
    Ok(())
}

/// Unstage whatever of the file is staged. `git reset` needs a HEAD, so a
/// repository with no commits yet falls back to `git rm --cached`.
pub fn unstage(cwd: &Path, path: &str) -> anyhow::Result<()> {
    let root = file_root(cwd, path)?;
    let cwd = root.as_path();
    if ref_exists(cwd, "HEAD")? {
        git_success(
            cwd,
            &["--literal-pathspecs", "reset", "-q", "HEAD", "--", path],
        )?;
    } else {
        git_success(
            cwd,
            &["--literal-pathspecs", "rm", "-q", "--cached", "--", path],
        )?;
    }
    Ok(())
}

/// Drop every change a path carries: `git restore --staged --worktree`
/// returns a tracked path to HEAD, while a path HEAD never knew — untracked,
/// or added to the index without a commit — is deleted outright.
pub fn discard(cwd: &Path, path: &str) -> anyhow::Result<()> {
    let root = file_root(cwd, path)?;
    let cwd = root.as_path();
    let status = git_stdout(
        cwd,
        &[
            "--literal-pathspecs",
            "status",
            "--porcelain=v1",
            "--",
            path,
        ],
    )?;
    let untracked = status
        .lines()
        .next()
        .is_some_and(|line| line.starts_with("??"));
    if untracked {
        git_success(cwd, &["--literal-pathspecs", "clean", "-fd", "--", path])?;
    } else if ref_exists(cwd, "HEAD")?
        && git_capture(cwd, &["cat-file", "-e", &format!("HEAD:{path}")])?
            .status
            .success()
    {
        git_success(
            cwd,
            &[
                "--literal-pathspecs",
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
                path,
            ],
        )?;
    } else {
        // No HEAD blob to restore to (a staged add, or a repository with no
        // commits yet): discarding removes the file from index and worktree.
        git_success(cwd, &["--literal-pathspecs", "rm", "-q", "-f", "--", path])?;
    }
    Ok(())
}

/// `git show <ref>:<path>` — the file's blob at a ref, for read-only views
/// of a committed version.
pub fn file_at_ref(cwd: &Path, path: &str, git_ref: &str) -> anyhow::Result<String> {
    ensure_repository(cwd)?;
    let output = crate::process::read_until(
        crate::command_env::search_path_command("git")
            .args(["show", &format!("{git_ref}:{path}")])
            .current_dir(cwd),
        std::time::Instant::now() + crate::process::READ_TIMEOUT,
        32 * 1024 * 1024,
    )?;
    if !output.status.success() {
        bail!(
            "Git file read failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// Append `path` to the repository root's `.gitignore`, once. Status paths
/// are already root-relative, so they land as patterns that anchor to the
/// file's own directory.
pub fn ignore(cwd: &Path, path: &str) -> anyhow::Result<()> {
    ensure_repository(cwd)?;
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(['\n', '\r', '\0'])
        || path
            .split('/')
            .any(|component| matches!(component, "." | ".."))
    {
        bail!("the path cannot be represented safely in .gitignore");
    }
    let mut pattern = String::from("/");
    for character in path.chars() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | ' ' | '#' | '!') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    let root = git_stdout(cwd, &["rev-parse", "--show-toplevel"])?;
    let gitignore = Path::new(root.trim()).join(".gitignore");
    let mut options = std::fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(&gitignore).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        bail!(".gitignore is a symbolic link");
    }
    let mut file = options.open(&gitignore).context("open .gitignore")?;
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .context("read .gitignore")?;
    if contents.lines().any(|line| line == pattern || line == path) {
        return Ok(());
    }
    let separator = if !contents.is_empty() && !contents.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    file.write_all(format!("{separator}{pattern}\n").as_bytes())
        .context("append to .gitignore")?;
    Ok(())
}

/// Integrate upstream: `git pull --rebase` or `--no-rebase`. A clean pull
/// reports `Clean`; a conflicted one leaves the integration in progress and
/// reports `Conflict`, leaving the caller to offer resolve/merge/abort.
/// When the upstream has nothing HEAD lacks — measured after refreshing its
/// tracking ref — the merge or rebase never runs and the pull reports
/// `UpToDate`: a no-op `git pull` still fires hooks, and the rebase form
/// refuses outright on a dirty tree it had no work to do in.
pub fn pull(cwd: &Path, strategy: PullStrategy) -> anyhow::Result<PullOutcome> {
    ensure_repository(cwd)?;
    // A stopped rebase or merge answers Conflict before anything else —
    // `git pull` would just fail on top of it.
    if let Some(in_progress) = sync_in_progress(cwd)? {
        return Ok(PullOutcome::Conflict {
            in_progress,
            files: conflicted_paths(cwd)?,
        });
    }
    if let Some((upstream, 0)) = upstream_pending(cwd)? {
        return Ok(PullOutcome::UpToDate { upstream });
    }
    let flag = match strategy {
        PullStrategy::Rebase => "--rebase",
        PullStrategy::Merge => "--no-rebase",
    };
    let output = git_capture(cwd, &["pull", flag])?;
    if output.status.success() {
        return Ok(PullOutcome::Clean);
    }
    if let Some(in_progress) = sync_in_progress(cwd)? {
        return Ok(PullOutcome::Conflict {
            in_progress,
            files: conflicted_paths(cwd)?,
        });
    }
    bail!("{}", command_error(&output))
}

/// Eligibility for the manual pull suggestion. Never fetches: the caller
/// observes the remote-tracking state established by the last fetch.
pub fn can_pull_clean_behind(cwd: &Path) -> anyhow::Result<bool> {
    if !crate::git_branch::upstream_status(cwd)
        .is_some_and(|upstream| upstream.ahead == 0 && upstream.behind > 0)
    {
        return Ok(false);
    }
    let git_dir = git_stdout(cwd, &["rev-parse", "--absolute-git-dir"])?;
    for state in [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_START",
        "sequencer",
        "index.lock",
        "HEAD.lock",
    ] {
        if Path::new(&git_dir).join(state).exists() {
            return Ok(false);
        }
    }
    Ok(git_stdout(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty())
}

/// Recheck the suggestion at execution and fast-forward only. Git's own
/// fast-forward guard also rejects divergence introduced by the fetch.
pub fn pull_clean_behind(cwd: &Path) -> anyhow::Result<PullOutcome> {
    ensure_repository(cwd)?;
    if !can_pull_clean_behind(cwd)? {
        bail!(
            "Pull changes is no longer available: the branch must be clean, strictly behind its upstream, and have no Git operation in progress"
        );
    }
    let output = git_capture(cwd, &["pull", "--no-rebase", "--ff-only", "--no-autostash"])?;
    if !output.status.success() {
        bail!("{}", command_error(&output));
    }
    Ok(PullOutcome::Clean)
}

/// The checkout's tracking ref and the commits it has that HEAD lacks —
/// `None` when there is nothing to measure: a detached HEAD, a branch
/// tracking nothing, or a tracking ref that still does not resolve after a
/// fetch (the remote branch is gone, or the config maps it nowhere). The
/// fetch runs scoped like [`fetch_upstream`]'s, so a `0` describes the
/// remote now rather than the last time anything fetched.
fn upstream_pending(cwd: &Path) -> anyhow::Result<Option<(String, u64)>> {
    let Some(branch) = git_optional_stdout(cwd, &["branch", "--show-current"])?
        .filter(|branch| !branch.is_empty())
    else {
        return Ok(None);
    };
    let Some(upstream) = branch_upstream(cwd, &branch)? else {
        return Ok(None);
    };
    let (remote, remote_branch) = fetch_source(cwd, &branch)?;
    // `.` tracks another local branch — nothing to fetch, the count reads it.
    if remote != "." {
        scoped_fetch(cwd, &remote, &remote_branch)?;
    }
    Ok(
        git_optional_stdout(cwd, &["rev-list", "--count", "HEAD..@{upstream}"])?
            .and_then(|count| count.parse::<u64>().ok())
            .map(|behind| (upstream, behind)),
    )
}

/// The working-tree paths still unmerged — what `git status` shows as
/// "both modified" (or added/deleted). `--diff-filter=U` covers every
/// unmerged status pair.
pub fn conflicted_paths(cwd: &Path) -> anyhow::Result<Vec<String>> {
    let stdout = git_stdout(cwd, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
    Ok(stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Abort a conflicted sync: `rebase --abort` while a rebase is stopped,
/// `merge --abort` while a merge is. A no-op when neither is in progress.
pub fn abort_sync(cwd: &Path) -> anyhow::Result<()> {
    match sync_in_progress(cwd)? {
        Some(SyncInProgress::Rebase) => {
            git_success(cwd, &["rebase", "--abort"])?;
        }
        Some(SyncInProgress::Merge) => {
            git_success(cwd, &["merge", "--abort"])?;
        }
        None => {}
    }
    Ok(())
}

/// `<branch>`'s configured upstream as a display name ("origin/main").
/// `for-each-ref`'s `%(upstream)` reads the branch config, where
/// `<branch>@{upstream}` fails outright when the remote-tracking ref is
/// missing — the exact shape of a first push to a not-yet-created remote
/// branch.
fn branch_upstream(cwd: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    Ok(git_optional_stdout(
        cwd,
        &[
            "for-each-ref",
            "--format=%(upstream)",
            &format!("refs/heads/{branch}"),
        ],
    )?
    // No upstream configured prints an empty line, not an error.
    .filter(|name| !name.is_empty())
    .map(|name| {
        name.strip_prefix("refs/remotes/")
            .or_else(|| name.strip_prefix("refs/heads/"))
            .unwrap_or(&name)
            .to_owned()
    }))
}

/// The base branch's upstream and the commits each side lacks — what the
/// landed notice's push affordance and the draft's sync strip read.
/// Local refs only: the counts run against the last-known
/// remote-tracking ref, never a fetch.
pub fn base_push_state(cwd: &Path, base: &str) -> anyhow::Result<BasePushState> {
    ensure_repository(cwd)?;
    let upstream = branch_upstream(cwd, base)?;
    let (ahead, behind) = upstream
        .as_deref()
        .and_then(|upstream| {
            git_optional_stdout(
                cwd,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{base}...{upstream}"),
                ],
            )
            .ok()
            .flatten()
            .and_then(|counts| {
                let mut sides = counts.split_whitespace();
                let ahead = sides.next()?.parse::<u64>().ok()?;
                let behind = sides.next()?.parse::<u64>().ok()?;
                Some((ahead, behind))
            })
        })
        .map(|(ahead, behind)| (Some(ahead), Some(behind)))
        .unwrap_or((None, None));
    Ok(BasePushState {
        upstream,
        ahead,
        behind,
    })
}

/// What `branch`'s upstream config fetches: `branch.<name>.remote` — "origin"
/// when unset, `.` when the upstream is another local branch — and the
/// remote branch `branch.<name>.merge` names, defaulting to `branch` itself.
fn fetch_source(cwd: &Path, branch: &str) -> anyhow::Result<(String, String)> {
    let remote = git_optional_stdout(cwd, &["config", &format!("branch.{branch}.remote")])?
        .unwrap_or_else(|| "origin".to_owned());
    let remote_branch = git_optional_stdout(cwd, &["config", &format!("branch.{branch}.merge")])?
        .and_then(|merge| merge.strip_prefix("refs/heads/").map(str::to_owned))
        .unwrap_or_else(|| branch.to_owned());
    Ok((remote, remote_branch))
}

/// `git fetch <remote> <branch>`, scoped so only that tracking ref (and
/// FETCH_HEAD) moves — the local branch and the working tree are untouched.
/// BatchMode makes a key that needs a passphrase fail fast rather than
/// prompt from a fetch the user did not ask for. A configured
/// `core.sshCommand` (or an exported GIT_SSH_COMMAND, which outranks the
/// `-c` flag) wins — that is the user's own setup.
fn scoped_fetch(cwd: &Path, remote: &str, remote_branch: &str) -> anyhow::Result<()> {
    let mut args: Vec<String> = Vec::new();
    if git_optional_stdout(cwd, &["config", "core.sshCommand"])?.is_none() {
        args.push("-c".to_owned());
        args.push("core.sshCommand=ssh -oBatchMode=yes".to_owned());
    }
    args.extend([
        "fetch".to_owned(),
        remote.to_owned(),
        remote_branch.to_owned(),
    ]);
    git_success(cwd, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    Ok(())
}

/// Refresh `base`'s remote-tracking ref. `Ok(false)` when `base` tracks a
/// local branch or nothing at all: there is no remote to ask.
pub fn fetch_upstream(cwd: &Path, base: &str) -> anyhow::Result<bool> {
    ensure_repository(cwd)?;
    if branch_upstream(cwd, base)?.is_none() {
        return Ok(false);
    }
    let (remote, remote_branch) = fetch_source(cwd, base)?;
    // `.` tracks another local branch — nothing remote to fetch.
    if remote == "." {
        return Ok(false);
    }
    scoped_fetch(cwd, &remote, &remote_branch)?;
    Ok(true)
}

/// Push `base` to its tracked upstream — the landed notice's follow-up.
/// When a checkout owns the base the push runs there, so `git push`
/// resolves the branch's configured upstream (including a remote branch
/// named differently); a base checked out nowhere goes by explicit refspec.
/// A non-fast-forward refusal reports `Rejected` — the caller syncs first —
/// while auth, hook, and network failures stay errors.
pub fn push_base(cwd: &Path, base: &str) -> anyhow::Result<PushBaseOutcome> {
    ensure_repository(cwd)?;
    let Some(upstream) = branch_upstream(cwd, base)? else {
        return Ok(PushBaseOutcome::NoUpstream {
            base: base.to_owned(),
        });
    };
    let ahead = git_optional_stdout(
        cwd,
        &["rev-list", "--count", &format!("{upstream}..{base}")],
    )?
    .and_then(|count| count.parse::<u64>().ok());
    if ahead == Some(0) {
        return Ok(PushBaseOutcome::UpToDate {
            base: base.to_owned(),
            upstream,
        });
    }
    let checkout = checkouts(cwd)?
        .into_iter()
        .find(|entry| entry.branch.as_deref() == Some(base))
        .map(|entry| entry.path);
    let output = match checkout {
        Some(path) => git_capture(&path, &["push"])?,
        None => {
            let remote = git_optional_stdout(cwd, &["config", &format!("branch.{base}.remote")])?
                .unwrap_or_else(|| "origin".to_owned());
            let remote_branch =
                git_optional_stdout(cwd, &["config", &format!("branch.{base}.merge")])?
                    .and_then(|merge| merge.strip_prefix("refs/heads/").map(str::to_owned))
                    .unwrap_or_else(|| base.to_owned());
            git_capture(cwd, &["push", &remote, &format!("{base}:{remote_branch}")])?
        }
    };
    if output.status.success() {
        return Ok(PushBaseOutcome::Pushed {
            base: base.to_owned(),
            upstream,
        });
    }
    let message = command_error(&output);
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    if stderr.contains("non-fast-forward") || stderr.contains("fetch first") {
        return Ok(PushBaseOutcome::Rejected {
            base: base.to_owned(),
            upstream,
            message,
        });
    }
    bail!("{message}")
}

/// `git pull` for a base branch — run inside the checkout that owns it, so
/// the integration, and a stopped one's conflict markers, land where the
/// branch lives. Returns the checkout it ran in.
pub fn sync_base(
    cwd: &Path,
    base: &str,
    strategy: PullStrategy,
) -> anyhow::Result<(PathBuf, PullOutcome)> {
    ensure_repository(cwd)?;
    let checkout = checkouts(cwd)?
        .into_iter()
        .find(|entry| entry.branch.as_deref() == Some(base))
        .map(|entry| entry.path)
        .ok_or_else(|| {
            anyhow::anyhow!("`{base}` is not checked out anywhere — sync it from its own checkout")
        })?;
    let outcome = pull(&checkout, strategy)?;
    Ok((checkout, outcome))
}

/// Whether a rebase or merge stopped on conflicts. Rebase state lives in
/// the `rebase-merge`/`rebase-apply` directories inside the worktree's git
/// dir — `REBASE_HEAD` itself lingers after a stopped rebase is continued
/// to completion, so it cannot stand in for them. `MERGE_HEAD` is removed
/// when the merge concludes, so the ref check is reliable there.
pub fn sync_in_progress(cwd: &Path) -> anyhow::Result<Option<SyncInProgress>> {
    if git_path_exists(cwd, "rebase-merge")? || git_path_exists(cwd, "rebase-apply")? {
        return Ok(Some(SyncInProgress::Rebase));
    }
    if ref_exists(cwd, "MERGE_HEAD")? {
        return Ok(Some(SyncInProgress::Merge));
    }
    Ok(None)
}

/// Whether `name` exists inside the worktree's git dir. `rev-parse
/// --git-path` resolves per-worktree metadata, so a linked worktree's own
/// `rebase-merge` answers correctly.
fn git_path_exists(cwd: &Path, name: &str) -> anyhow::Result<bool> {
    let path = git_stdout(cwd, &["rev-parse", "--git-path", name])?;
    Ok(cwd.join(path).exists())
}

/// The commit list a landed outcome carries; `ahead` stays the true total
/// when a land sends more.
const LANDED_COMMITS_LIMIT: usize = 50;

/// Land the checkout's commits on its base branch: rebase onto it — or merge
/// it in with `PullStrategy::Merge` — then fast-forward the base to the
/// result. `base` is the session's recorded base; [`land_base`] resolves the
/// fallback when it is absent or stale. A base that already contains every
/// commit reports `AlreadyLanded` — a land's Resolve-in-chat agent finishing
/// the fast-forward itself lands here on the next run. A stopped
/// integration reports `Conflict` and leaves the rebase or merge in
/// progress; re-running while stopped reports the same conflict again
/// rather than erroring.
pub fn land(cwd: &Path, base: Option<&str>, strategy: PullStrategy) -> anyhow::Result<LandOutcome> {
    let job = enqueue_land(cwd, uuid::Uuid::new_v4(), None, base, strategy)?;
    match crate::landing_queue::wait(job.id)? {
        waku_protocol::landing::LandingResult::Land { outcome } => Ok(outcome),
        waku_protocol::landing::LandingResult::Failed { message } => bail!("{message}"),
        _ => bail!("unexpected landing result"),
    }
}

pub fn enqueue_land(
    cwd: &Path,
    id: uuid::Uuid,
    task: Option<uuid::Uuid>,
    base: Option<&str>,
    strategy: PullStrategy,
) -> anyhow::Result<waku_protocol::landing::LandingJob> {
    let workspace = cwd.to_path_buf();
    let target = base.map(str::to_owned);
    crate::landing_queue::enqueue(
        cwd,
        id,
        task,
        waku_protocol::landing::LandingKind::Land,
        base,
        strategy,
        move |permit| {
            Ok(waku_protocol::landing::LandingResult::Land {
                outcome: land_with_permit(&workspace, target.as_deref(), strategy, permit)?,
            })
        },
    )
}

pub fn land_with_permit(
    cwd: &Path,
    base: Option<&str>,
    strategy: PullStrategy,
    permit: &crate::landing_queue::LandingPermit,
) -> anyhow::Result<LandOutcome> {
    permit.check_repository(cwd)?;
    ensure_repository(cwd)?;
    let Some(base) = land_base(cwd, base)? else {
        bail!("could not find a base branch to land on");
    };
    permit.resolved_base(&base);
    if let Some(in_progress) = sync_in_progress(cwd)? {
        return Ok(LandOutcome::Conflict {
            base,
            in_progress,
            files: conflicted_paths(cwd)?,
        });
    }
    let base_head = git_stdout(
        cwd,
        &["rev-parse", "--verify", &format!("refs/heads/{base}")],
    )?;
    if is_ancestor(cwd, "HEAD", &base_head)? {
        return Ok(LandOutcome::AlreadyLanded { base });
    }
    if !is_ancestor(cwd, &base_head, "HEAD")? {
        // Diverged history integrates first. Rebase and merge both require a
        // clean tree; refuse rather than autostash, whose pop conflicts land
        // after the integration's own machinery is gone.
        if has_tracked_changes(cwd)? {
            bail!("commit or stash your changes before landing");
        }
        let output = match strategy {
            PullStrategy::Rebase => capture_landing_git(cwd, &["rebase", &base_head])?,
            PullStrategy::Merge => capture_landing_git(cwd, &["merge", "--no-edit", &base_head])?,
        };
        if !output.status.success() {
            if let Some(in_progress) = sync_in_progress(cwd)? {
                return Ok(LandOutcome::Conflict {
                    base,
                    in_progress,
                    files: conflicted_paths(cwd)?,
                });
            }
            bail!("{}", command_error(&output));
        }
    }
    // The range must resolve before the base moves: after the fast-forward
    // `base..HEAD` is empty. These are the commits that land, newest first.
    let range = format!("{base_head}..HEAD");
    let ahead = git_optional_stdout(cwd, &["rev-list", "--count", &range])?
        .and_then(|count| count.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let commits = log_commits(cwd, &[range], 0, LANDED_COMMITS_LIMIT)?;
    fast_forward_base(cwd, &base, &base_head)?;
    Ok(LandOutcome::Landed {
        base,
        commits,
        ahead,
    })
}

/// Move the checkout onto a different base branch without landing:
/// `git rebase --onto <base> <upstream>` replays the commits after
/// `upstream` — the recorded old base, or the merge-base of HEAD and `base`
/// when it is absent or no longer resolves — while `PullStrategy::Merge`
/// merges `base` in instead. Unlike [`land`] nothing is fast-forwarded, and
/// a HEAD that already contains `base` reports `Rebased` without touching
/// history. Both strategies require a clean tree. A stopped integration
/// reports `Conflict` and leaves the rebase or merge in progress;
/// re-running while stopped reports the same conflict again.
pub fn rebase_onto(
    cwd: &Path,
    base: &str,
    onto: Option<&str>,
    strategy: PullStrategy,
) -> anyhow::Result<RebaseOutcome> {
    ensure_repository(cwd)?;
    if let Some(in_progress) = sync_in_progress(cwd)? {
        return Ok(RebaseOutcome::Conflict {
            base: base.to_owned(),
            in_progress,
            files: conflicted_paths(cwd)?,
        });
    }
    if !ref_exists(cwd, &format!("refs/heads/{base}"))? {
        bail!("unknown base branch {base}");
    }
    if is_ancestor(cwd, base, "HEAD")? {
        return Ok(RebaseOutcome::Rebased {
            base: base.to_owned(),
        });
    }
    if has_tracked_changes(cwd)? {
        bail!("commit or stash your changes before changing the base branch");
    }
    let output = match strategy {
        PullStrategy::Rebase => {
            let upstream = match onto {
                Some(onto) if ref_exists(cwd, onto)? => onto.to_owned(),
                _ => git_optional_stdout(cwd, &["merge-base", "HEAD", base])?
                    .filter(|sha| !sha.is_empty())
                    .context("no common history with the new base")?,
            };
            git_capture(cwd, &["rebase", "--onto", base, &upstream])?
        }
        PullStrategy::Merge => git_capture(cwd, &["merge", "--no-edit", base])?,
    };
    if !output.status.success() {
        if let Some(in_progress) = sync_in_progress(cwd)? {
            return Ok(RebaseOutcome::Conflict {
                base: base.to_owned(),
                in_progress,
                files: conflicted_paths(cwd)?,
            });
        }
        bail!("{}", command_error(&output));
    }
    Ok(RebaseOutcome::Rebased {
        base: base.to_owned(),
    })
}

/// The branch a land rebases onto and fast-forwards: the recorded base while
/// it still exists as a local branch, then the remote's default
/// (`origin/HEAD`), then the branch the primary checkout holds, then
/// `main`/`master`. The checkout's own branch never qualifies — being on the
/// base means there is nothing to land.
pub fn land_base(cwd: &Path, recorded: Option<&str>) -> anyhow::Result<Option<String>> {
    let current = git_optional_stdout(cwd, &["branch", "--show-current"])?
        .filter(|branch| !branch.is_empty());
    let usable = |candidate: Option<String>| -> anyhow::Result<Option<String>> {
        let Some(name) = candidate else {
            return Ok(None);
        };
        if current.as_deref() == Some(name.as_str())
            || !ref_exists(cwd, &format!("refs/heads/{name}"))?
        {
            return Ok(None);
        }
        Ok(Some(name))
    };
    if let Some(base) = usable(recorded.map(str::to_owned))? {
        return Ok(Some(base));
    }
    let remote_default = git_optional_stdout(
        cwd,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )?
    .and_then(|name| name.strip_prefix("origin/").map(str::to_owned));
    if let Some(base) = usable(remote_default)? {
        return Ok(Some(base));
    }
    if let Some(base) = usable(
        checkouts(cwd)?
            .into_iter()
            .next()
            .and_then(|entry| entry.branch),
    )? {
        return Ok(Some(base));
    }
    for candidate in ["main", "master"] {
        if let Some(base) = usable(Some(candidate.to_owned()))? {
            return Ok(Some(base));
        }
    }
    Ok(None)
}

fn land_target_on_base(cwd: &Path, base: String) -> anyhow::Result<Option<LandTarget>> {
    let ahead = git_optional_stdout(cwd, &["rev-list", "--count", &format!("{base}..HEAD")])?
        .and_then(|count| count.parse::<u64>().ok())
        .unwrap_or(0);
    Ok((ahead > 0).then_some(LandTarget {
        branch: base,
        ahead,
    }))
}

/// Move `base` to HEAD. A base another worktree owns gets a real `--ff-only`
/// merge there — its index and files advance too. An unchecked base moves with
/// a compare-and-swap ref update; an external ref move must never be lost.
fn fast_forward_base(cwd: &Path, base: &str, expected: &str) -> anyhow::Result<()> {
    let head = git_stdout(cwd, &["rev-parse", "HEAD"])?;
    let checkouts: Vec<_> = checkouts(cwd)?
        .into_iter()
        .filter(|entry| entry.branch.as_deref() == Some(base))
        .collect();
    match checkouts.as_slice() {
        [checkout] => {
            let output = capture_landing_git(&checkout.path, &["merge", "--ff-only", &head])?;
            if !output.status.success() {
                bail!("Git command failed: {}", command_error(&output));
            }
        }
        [] => {
            git_success(
                cwd,
                &["update-ref", &format!("refs/heads/{base}"), &head, expected],
            )?;
        }
        _ => bail!("the base branch {base:?} is checked out in multiple worktrees"),
    }
    Ok(())
}

fn capture_landing_git(cwd: &Path, args: &[&str]) -> anyhow::Result<CapturedOutput> {
    const INDEX_LOCK_RETRIES: usize = 5;
    const INDEX_LOCK_RETRY_DELAY: Duration = Duration::from_secs(1);

    let mut output = git_capture(cwd, args)?;
    for _ in 0..INDEX_LOCK_RETRIES {
        if output.status.success() || !index_lock_contended(&output.stderr) {
            break;
        }
        std::thread::sleep(INDEX_LOCK_RETRY_DELAY);
        // A rebase or merge that left operation state needs explicit recovery.
        if sync_in_progress(cwd)?.is_some() {
            break;
        }
        output = git_capture(cwd, args)?;
    }
    Ok(output)
}

fn index_lock_contended(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).lines().any(|line| {
        line.strip_prefix("error: Unable to create '")
            .or_else(|| line.strip_prefix("fatal: Unable to create '"))
            .and_then(|line| line.strip_suffix("': File exists."))
            .is_some_and(|path| path.rsplit(['/', '\\']).next() == Some("index.lock"))
    })
}

/// `git merge-base --is-ancestor`: true when `ancestor` is reachable from
/// `descendant`, including when they name the same commit.
fn is_ancestor(cwd: &Path, ancestor: &str, descendant: &str) -> anyhow::Result<bool> {
    Ok(
        git_capture(cwd, &["merge-base", "--is-ancestor", ancestor, descendant])?
            .status
            .success(),
    )
}

/// Staged or unstaged changes to tracked files — what `git rebase` refuses
/// to run on. Untracked files never block it.
fn has_tracked_changes(cwd: &Path) -> anyhow::Result<bool> {
    Ok(!git_stdout(cwd, &["status", "--porcelain=v1", "--untracked-files=no"])?.is_empty())
}

/// One `git worktree list --porcelain` entry: the checkout's path and the
/// branch it holds — `None` for a detached or bare worktree.
struct Checkout {
    path: PathBuf,
    branch: Option<String>,
}

/// Every checkout Git knows about; the primary worktree always leads.
fn checkouts(cwd: &Path) -> anyhow::Result<Vec<Checkout>> {
    let list = git_stdout(cwd, &["worktree", "list", "--porcelain"])?;
    let mut entries = Vec::new();
    let mut path = None;
    for line in list.lines() {
        if let Some(worktree) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(worktree));
        } else if let Some(reference) = line.strip_prefix("branch refs/heads/") {
            if let Some(path) = path.take() {
                entries.push(Checkout {
                    path,
                    branch: Some(reference.to_owned()),
                });
            }
        } else if (line == "detached" || line == "bare")
            && let Some(path) = path.take()
        {
            entries.push(Checkout { path, branch: None });
        }
    }
    Ok(entries)
}

/// One commit's metadata for a transcript reference or diff modal. `sha` may
/// be any revision Git resolves to a commit, including an abbreviated hash.
pub fn commit(cwd: &Path, sha: &str) -> anyhow::Result<CommitEntry> {
    ensure_repository(cwd)?;
    let output = git_stdout(
        cwd,
        &[
            "show",
            "-s",
            "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%b",
            sha,
        ],
    )?;
    let mut fields = output.split('\x1f');
    let full_sha = fields.next().unwrap_or_default().trim().to_owned();
    if full_sha.is_empty() {
        bail!("unknown commit {sha}");
    }
    let (additions, deletions) = commit_numstat(cwd, sha)?;
    Ok(CommitEntry {
        sha: full_sha,
        short_sha: fields.next().unwrap_or_default().to_owned(),
        author: fields.next().unwrap_or_default().to_owned(),
        author_email: fields.next().unwrap_or_default().to_owned(),
        authored_at: fields
            .next()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(0),
        subject: fields.next().unwrap_or_default().to_owned(),
        body: fields.next().unwrap_or_default().trim().to_owned(),
        additions,
        deletions,
    })
}

/// `git log` on HEAD, paged. A repository with no commits yet reads as an
/// empty history rather than an error.
pub fn commits(cwd: &Path, skip: usize, limit: usize) -> anyhow::Result<Vec<CommitEntry>> {
    ensure_repository(cwd)?;
    if !ref_exists(cwd, "HEAD")? {
        return Ok(Vec::new());
    }
    log_commits(cwd, &[], skip, limit)
}

/// `git log` for the selected new-task base branch, paged. When no branch was
/// selected, resolve the repository default the same way worktree creation
/// does. A missing or unborn ref has no history yet.
pub fn base_commits(
    cwd: &Path,
    base: Option<&str>,
    skip: usize,
    limit: usize,
) -> anyhow::Result<Vec<CommitEntry>> {
    ensure_repository(cwd)?;
    let Some(base_commit) = resolve_commit_base(cwd, base)? else {
        return Ok(Vec::new());
    };
    log_commits(cwd, &[base_commit], skip, limit)
}

fn resolve_commit_base(cwd: &Path, base: Option<&str>) -> anyhow::Result<Option<String>> {
    let base_ref = match base {
        Some(base) => base.to_owned(),
        None => match crate::worktree::default_base_ref(cwd) {
            Ok(base_ref) => base_ref,
            Err(_error) if !ref_exists(cwd, "HEAD")? => return Ok(None),
            Err(error) => return Err(error),
        },
    };
    let base_expression = format!("{base_ref}^{{commit}}");
    git_optional_stdout(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &base_expression,
        ],
    )
}

/// `git log <upstream> --not HEAD`: the commits the tracking branch has that
/// the checkout lacks — what a pull would bring in. Empty when the branch
/// has no upstream.
pub fn upstream_commits(cwd: &Path, skip: usize, limit: usize) -> anyhow::Result<Vec<CommitEntry>> {
    ensure_repository(cwd)?;
    let Some(upstream) = upstream(cwd)? else {
        return Ok(Vec::new());
    };
    let revs = if ref_exists(cwd, "HEAD")? {
        vec![upstream, "--not".to_owned(), "HEAD".to_owned()]
    } else {
        vec![upstream]
    };
    log_commits(cwd, &revs, skip, limit)
}

pub fn log_commits(
    cwd: &Path,
    revs: &[String],
    skip: usize,
    limit: usize,
) -> anyhow::Result<Vec<CommitEntry>> {
    let mut entries = commit_metadata(cwd, revs, skip, limit)?;
    let stats = commit_numstats(cwd, revs, skip, limit)?;
    attach_commit_stats(&mut entries, &stats);
    Ok(entries)
}

fn commit_metadata(
    cwd: &Path,
    revs: &[String],
    skip: usize,
    limit: usize,
) -> anyhow::Result<Vec<CommitEntry>> {
    let mut args = vec![
        "log".to_owned(),
        "-z".to_owned(),
        format!("--skip={skip}"),
        format!("-n{limit}"),
        "--format=%H%x00%h%x00%an%x00%ae%x00%at%x00%s%x00%b".to_owned(),
    ];
    args.extend(revs.iter().cloned());
    let output = git_stdout(cwd, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let mut fields = output.split_terminator('\0');
    Ok(std::iter::from_fn(|| {
        Some(CommitEntry {
            sha: fields.next()?.to_owned(),
            short_sha: fields.next()?.to_owned(),
            author: fields.next()?.to_owned(),
            author_email: fields.next()?.to_owned(),
            authored_at: fields.next()?.parse().unwrap_or(0),
            subject: fields.next()?.to_owned(),
            body: fields.next()?.trim().to_owned(),
            additions: 0,
            deletions: 0,
        })
    })
    .collect())
}

fn attach_commit_stats(entries: &mut [CommitEntry], stats: &HashMap<String, (u64, u64)>) {
    for entry in entries {
        (entry.additions, entry.deletions) = stats.get(&entry.sha).copied().unwrap_or_default();
    }
}

/// Search in Git log order with bounded metadata reads. The offset identifies
/// the next unexamined position after the last returned match.
pub fn search_commits(
    cwd: &Path,
    scope: &CommitSearchScope,
    query: &str,
    offset: usize,
) -> anyhow::Result<(Vec<CommitEntry>, Option<usize>)> {
    const PAGE_SIZE: usize = 50;
    const SCAN_SIZE: usize = 512;
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Ok((Vec::new(), None));
    }
    ensure_repository(cwd)?;
    let head = git_optional_stdout(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let revs = match scope {
        CommitSearchScope::Head => {
            let Some(head) = head else {
                return Ok((Vec::new(), None));
            };
            vec![head]
        }
        CommitSearchScope::Base { branch } => {
            let Some(base) = resolve_commit_base(cwd, branch.as_deref())? else {
                return Ok((Vec::new(), None));
            };
            vec![base]
        }
        CommitSearchScope::AllRefs => {
            // Use branch and tag tips, excluding app-managed checkpoint refs
            // and the stash. Include a detached HEAD when present.
            let mut revs: Vec<String> = ["--branches", "--remotes", "--tags"]
                .map(str::to_owned)
                .into();
            revs.extend(head);
            let tips = git_stdout(
                cwd,
                &["rev-list", "--no-walk"]
                    .into_iter()
                    .chain(revs.iter().map(String::as_str))
                    .collect::<Vec<_>>(),
            )?;
            if tips.is_empty() {
                return Ok((Vec::new(), None));
            }
            tips.lines().map(str::to_owned).collect()
        }
    };

    let mut entries = Vec::new();
    let mut scan_offset = offset;
    let mut next_offset = None;
    let mut has_more = false;
    while !has_more {
        let batch = commit_metadata(cwd, &revs, scan_offset, SCAN_SIZE)?;
        let count = batch.len();
        for (index, entry) in batch.into_iter().enumerate() {
            let matches = (query.len() >= 4 && entry.sha.starts_with(&query))
                || [
                    &entry.subject,
                    &entry.body,
                    &entry.author,
                    &entry.author_email,
                ]
                .into_iter()
                .any(|field| field.to_lowercase().contains(&query));
            if matches {
                if entries.len() == PAGE_SIZE {
                    has_more = true;
                    break;
                }
                entries.push(entry);
                next_offset = Some(scan_offset + index + 1);
            }
        }
        if count < SCAN_SIZE {
            break;
        }
        scan_offset += count;
    }
    if !entries.is_empty() {
        let stats_revs = std::iter::once("--no-walk=unsorted".to_owned())
            .chain(entries.iter().map(|entry| entry.sha.clone()))
            .collect::<Vec<_>>();
        let stats = commit_numstats(cwd, &stats_revs, 0, entries.len())?;
        attach_commit_stats(&mut entries, &stats);
    }
    Ok((entries, next_offset.filter(|_| has_more)))
}

/// One commit's `+/-` totals. `--numstat` reports `-\t-` for binary files,
/// which simply contribute no line counts here, matching the commit list.
fn commit_numstat(cwd: &Path, sha: &str) -> anyhow::Result<(u64, u64)> {
    let output = git_stdout(
        cwd,
        &["show", "--no-relative", "--numstat", "--format=", sha],
    )?;
    Ok(output.lines().fold((0, 0), |(additions, deletions), line| {
        let mut fields = line.split('\t');
        (
            additions
                + fields
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0),
            deletions
                + fields
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0),
        )
    }))
}

/// Per-commit `+/-` totals for the same `git log` page, keyed by full sha.
/// `--numstat` prints each commit's `add\tdel\tpath` lines after its format
/// record; the leading `\x1e` keeps the two aligned when the diff is empty
/// (merges, binary-only changes), which `--numstat` simply omits lines for.
fn commit_numstats(
    cwd: &Path,
    revs: &[String],
    skip: usize,
    limit: usize,
) -> anyhow::Result<HashMap<String, (u64, u64)>> {
    let mut args = vec![
        "log".to_owned(),
        format!("--skip={skip}"),
        format!("-n{limit}"),
        "--format=%x1e%H".to_owned(),
        "--no-relative".to_owned(),
        "--numstat".to_owned(),
    ];
    args.extend(revs.iter().cloned());
    let output = git_stdout(cwd, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let mut stats = HashMap::new();
    for record in output.split('\x1e') {
        let mut lines = record.lines();
        let Some(sha) = lines.next().map(str::trim).filter(|sha| !sha.is_empty()) else {
            continue;
        };
        let totals = lines.fold((0u64, 0u64), |(additions, deletions), line| {
            let mut fields = line.splitn(3, '\t');
            match (
                fields.next().and_then(|value| value.parse::<u64>().ok()),
                fields.next().and_then(|value| value.parse::<u64>().ok()),
            ) {
                (Some(added), Some(deleted)) => (additions + added, deletions + deleted),
                _ => (additions, deletions),
            }
        });
        stats.insert(sha.to_owned(), totals);
    }
    Ok(stats)
}

/// `rev-list --left-right --count HEAD...<upstream>`: commits each side has
/// that the other lacks.
fn ahead_behind(cwd: &Path, upstream: &str) -> anyhow::Result<(u64, u64)> {
    let output = git_stdout(
        cwd,
        &[
            "rev-list",
            "--count",
            "--left-right",
            &format!("HEAD...{upstream}"),
        ],
    )?;
    let mut sides = output.split('\t');
    let ahead = sides
        .next()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let behind = sides
        .next()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Ok((ahead, behind))
}

/// Whether `rev-parse --verify` resolves the ref.
fn ref_exists(cwd: &Path, reference: &str) -> anyhow::Result<bool> {
    let output = git_capture(cwd, &["rev-parse", "--verify", "--quiet", reference])
        .context("failed to resolve Git ref")?;
    Ok(output.status.success())
}

/// Per-path `additions/deletions` from a `--numstat -z` diff. With `-z` each
/// record is `add\tdel\tpath\0`; a rename leaves the path empty and follows
/// with `old\0new\0`, and the postimage name keys the map.
fn numstat_map(cwd: &Path, args: &[&str]) -> anyhow::Result<HashMap<String, (u64, u64)>> {
    let output = git_stdout(cwd, args)?;
    let mut map = HashMap::new();
    let mut fields = output.split('\0').filter(|field| !field.is_empty());
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let additions = parts.next().and_then(|value| value.parse::<u64>().ok());
        let deletions = parts.next().and_then(|value| value.parse::<u64>().ok());
        let path = match parts.next() {
            Some(path) => path.to_owned(),
            None => continue,
        };
        // A rename's path field is empty; the next two fields carry the old
        // then new path, and the change belongs to the new one.
        let path = if path.is_empty() {
            let Some(_old) = fields.next() else { break };
            let Some(new) = fields.next() else { break };
            new.to_owned()
        } else {
            path
        };
        map.insert(path, (additions.unwrap_or(0), deletions.unwrap_or(0)));
    }
    Ok(map)
}

#[cfg(test)]
mod host_tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    fn run_git(cwd: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .status()
            .expect("git should run");
        assert!(status.success(), "git {:?} failed", args);
    }

    fn repository() -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("waku-git-panel-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        run_git(&directory, &["init", "-q"]);
        run_git(&directory, &["config", "user.email", "test@example.com"]);
        run_git(&directory, &["config", "user.name", "Test"]);
        directory
    }

    #[test]
    fn ignore_adds_a_literal_root_relative_pattern_without_overwriting_existing_data() {
        let cwd = repository();
        let gitignore = cwd.join(".gitignore");
        std::fs::write(&gitignore, "existing-no-newline").unwrap();
        let path = "[cache]* !.txt";
        ignore(&cwd, path).unwrap();
        ignore(&cwd, path).unwrap();
        let contents = std::fs::read_to_string(&gitignore).unwrap();
        assert_eq!(contents, "existing-no-newline\n/\\[cache\\]\\*\\ \\!.txt\n");
        let check = |candidate: &str| {
            Command::new("git")
                .args(["check-ignore", "-q", "--no-index", "--", candidate])
                .current_dir(&cwd)
                .status()
                .unwrap()
                .success()
        };
        assert!(check(path));
        assert!(!check("cacheABC !.txt"));
        std::fs::write(&gitignore, [0xff, 0xfe]).unwrap();
        assert!(ignore(&cwd, "other").is_err());
        assert_eq!(std::fs::read(&gitignore).unwrap(), [0xff, 0xfe]);
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn ignore_does_not_follow_a_gitignore_symlink() {
        let cwd = repository();
        let target = cwd.join("protected");
        std::fs::write(&target, "untouched").unwrap();
        std::os::unix::fs::symlink(&target, cwd.join(".gitignore")).unwrap();
        assert!(ignore(&cwd, "file").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[test]
    fn inspect_splits_staged_and_unstaged_halves_of_one_file() {
        let cwd = repository();
        std::fs::write(cwd.join("file.txt"), "one\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        run_git(&cwd, &["commit", "-qm", "init"]);
        std::fs::write(cwd.join("file.txt"), "one\ntwo\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        std::fs::write(cwd.join("file.txt"), "one\ntwo\nthree\n").unwrap();

        let snapshot = inspect(&cwd, None).unwrap().unwrap();
        assert_eq!(snapshot.staged.len(), 1);
        assert_eq!(snapshot.unstaged.len(), 1);
        assert_eq!(snapshot.staged[0].path, "file.txt");
        assert_eq!(snapshot.staged[0].additions, 1);
        assert_eq!(snapshot.unstaged[0].path, "file.txt");
        assert_eq!(snapshot.unstaged[0].additions, 1);
    }

    #[test]
    fn inspect_lists_untracked_files_without_counts() {
        let cwd = repository();
        run_git(&cwd, &["commit", "-qm", "init", "--allow-empty"]);
        std::fs::write(cwd.join("new.txt"), "hello\n").unwrap();

        let snapshot = inspect(&cwd, None).unwrap().unwrap();
        assert_eq!(snapshot.unstaged.len(), 1);
        assert!(snapshot.unstaged[0].untracked);
        assert_eq!(snapshot.unstaged[0].status, "??");
    }

    #[test]
    fn inspect_reports_head_and_tracks_new_commits() {
        let cwd = repository();
        assert_eq!(inspect(&cwd, None).unwrap().unwrap().head, None);
        run_git(&cwd, &["commit", "-qm", "first", "--allow-empty"]);
        let first = inspect(&cwd, None).unwrap().unwrap().head.unwrap();
        run_git(&cwd, &["commit", "-qm", "second", "--allow-empty"]);
        let second = inspect(&cwd, None).unwrap().unwrap().head.unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), second.len());
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[test]
    fn nested_panel_actions_target_one_literal_repository_path() {
        let root = repository();
        let nested = root.join("src");
        std::fs::create_dir(&nested).unwrap();
        let selected = "file[1].txt";
        let paths = [
            root.join(selected),
            root.join("file1.txt"),
            nested.join(selected),
        ];
        for path in &paths {
            std::fs::write(path, "base\n").unwrap();
        }
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-qm", "init"]);
        run_git(&root, &["config", "diff.relative", "true"]);
        for path in &paths {
            std::fs::write(path, "edited\n").unwrap();
        }
        stage(&nested, selected).unwrap();
        let panel = inspect(&nested, None).unwrap().unwrap();
        assert_eq!(panel.staged.len(), 1);
        assert_eq!(panel.staged[0].path, selected);
        assert_eq!(panel.staged[0].additions, 1);
        std::fs::write(&paths[0], "revised\n").unwrap();
        stage(&nested, selected).unwrap();
        let revised = inspect(&nested, None).unwrap().unwrap();
        assert_ne!(panel.staged_revision, revised.staged_revision);
        unstage(&nested, selected).unwrap();
        assert!(inspect(&nested, None).unwrap().unwrap().staged.is_empty());
        discard(&nested, selected).unwrap();
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "base\n");
        for path in &paths[1..] {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "edited\n");
        }
        assert!(discard(&nested, "../file1.txt").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_untracked_file_actions_preserve_other_matches() {
        let original = repository();
        let root = original.with_file_name(format!(
            "{} space ",
            original.file_name().unwrap().to_string_lossy()
        ));
        std::fs::rename(original, &root).unwrap();
        let nested = root.join("src");
        std::fs::create_dir(&nested).unwrap();
        let selected = "new[1].txt";
        let sibling = root.join("new1.txt");
        std::fs::write(root.join(selected), "new\n").unwrap();
        std::fs::write(&sibling, "keep\n").unwrap();
        stage(&nested, selected).unwrap();
        assert_eq!(git_stdout(&root, &["ls-files"]).unwrap(), selected);
        unstage(&nested, selected).unwrap();
        assert!(git_stdout(&root, &["ls-files"]).unwrap().is_empty());
        discard(&nested, selected).unwrap();
        assert!(!root.join(selected).exists());
        assert_eq!(std::fs::read_to_string(sibling).unwrap(), "keep\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stage_and_unstage_move_a_file_between_lists() {
        let cwd = repository();
        run_git(&cwd, &["commit", "-qm", "init", "--allow-empty"]);
        std::fs::write(cwd.join("file.txt"), "hello\n").unwrap();

        stage(&cwd, "file.txt").unwrap();
        let snapshot = inspect(&cwd, None).unwrap().unwrap();
        assert_eq!(snapshot.staged.len(), 1);
        assert!(snapshot.unstaged.is_empty());

        // No HEAD yet: unstage falls back to `git rm --cached`.
        unstage(&cwd, "file.txt").unwrap();
        let snapshot = inspect(&cwd, None).unwrap().unwrap();
        assert!(snapshot.staged.is_empty());
        assert!(snapshot.unstaged[0].untracked);
    }

    #[test]
    fn unstage_uses_reset_once_head_exists() {
        let cwd = repository();
        std::fs::write(cwd.join("file.txt"), "one\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        run_git(&cwd, &["commit", "-qm", "init"]);
        std::fs::write(cwd.join("file.txt"), "one\ntwo\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);

        unstage(&cwd, "file.txt").unwrap();
        let snapshot = inspect(&cwd, None).unwrap().unwrap();
        assert!(snapshot.staged.is_empty());
        assert_eq!(snapshot.unstaged.len(), 1);
        assert!(!snapshot.unstaged[0].untracked);
    }

    #[test]
    fn commits_page_through_log() {
        let cwd = repository();
        for index in 0..5 {
            run_git(
                &cwd,
                &["commit", "-qm", &format!("commit {index}"), "--allow-empty"],
            );
        }
        let page = commits(&cwd, 1, 2).unwrap();
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].subject, "commit 3");
        assert_eq!(page[1].subject, "commit 2");
        assert_eq!(page[0].short_sha.len(), 7);
        assert_eq!(page[0].author, "Test");
        assert_eq!(page[0].author_email, "test@example.com");
        assert!(page[0].authored_at > 0);
        assert_eq!((page[0].additions, page[0].deletions), (0, 0));
    }

    #[test]
    fn commit_search_finds_older_metadata_and_respects_scope() {
        let cwd = repository();
        run_git(&cwd, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        assert!(
            search_commits(&cwd, &CommitSearchScope::AllRefs, "any", 0)
                .unwrap()
                .0
                .is_empty()
        );

        std::fs::write(cwd.join("file.txt"), "one\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        run_git(
            &cwd,
            &["commit", "-qm", "Add file", "-m", "Body with [literal]"],
        );
        let old = git_stdout(&cwd, &["rev-parse", "HEAD"]).unwrap();

        // Import a deep history with a single Git process so the fixture is
        // cheap and the match must cross an internal scan batch.
        let mut history = String::new();
        for index in 0..525 {
            use std::fmt::Write as _;
            let subject = if index % 10 == 0 {
                "Periodic match"
            } else {
                "Filler"
            };
            write!(
                history,
                "commit refs/heads/main\ncommitter Test <test@example.com> {} +0000\ndata {}\n{subject}\n",
                1_800_000_000 + index,
                subject.len()
            ).unwrap();
            if index == 0 {
                writeln!(history, "from {old}").unwrap();
            }
            history.push('\n');
        }
        let mut command = crate::command_env::search_path_command("git");
        command.current_dir(&cwd).args(["fast-import", "--quiet"]);
        let output = crate::process::output(
            &mut command,
            std::time::Instant::now() + crate::process::READ_TIMEOUT,
            crate::process::OutputLimit::Exact(crate::process::MAX_METADATA_BYTES),
            Some(history.as_bytes()),
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let search_head = |query| {
            search_commits(&cwd, &CommitSearchScope::Head, query, 0)
                .unwrap()
                .0
        };
        let matches = search_head("[LITERAL]");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].sha, old);
        assert_eq!(matches[0].additions, 1);
        assert_eq!(search_head(&old[..8])[0].sha, old);
        assert!(search_head("[missing]").is_empty());

        let (first, next) =
            search_commits(&cwd, &CommitSearchScope::Head, "periodic match", 0).unwrap();
        let (last, end) = search_commits(
            &cwd,
            &CommitSearchScope::Head,
            "periodic match",
            next.unwrap(),
        )
        .unwrap();
        assert_eq!((first.len(), last.len(), end), (50, 3, None));
        assert!(
            first
                .iter()
                .all(|entry| last.iter().all(|later| later.sha != entry.sha))
        );

        // A remote-tracking ref can contain commits outside the checked-out
        // branch. The draft base can scope directly to that same history.
        run_git(&cwd, &["checkout", "-q", "--detach", &old]);
        run_git(
            &cwd,
            &[
                "commit",
                "-qm",
                "Other side",
                "--author",
                "Search Author <elsewhere@example.com>",
                "--allow-empty",
            ],
        );
        let other = git_stdout(&cwd, &["rev-parse", "HEAD"]).unwrap();
        run_git(&cwd, &["update-ref", "refs/remotes/origin/other", &other]);
        run_git(&cwd, &["checkout", "-q", "main"]);
        assert!(search_head("search author").is_empty());
        let (all, _) =
            search_commits(&cwd, &CommitSearchScope::AllRefs, "search author", 0).unwrap();
        assert_eq!(all[0].sha, other);
        let (base, _) = search_commits(
            &cwd,
            &CommitSearchScope::Base {
                branch: Some("origin/other".into()),
            },
            "elsewhere@example.com",
            0,
        )
        .unwrap();
        assert_eq!(base[0].sha, other);
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[test]
    fn commits_carry_numstat_totals() {
        let cwd = repository();
        std::fs::write(cwd.join("file.txt"), "one\ntwo\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        run_git(&cwd, &["commit", "-qm", "init"]);
        std::fs::write(cwd.join("file.txt"), "one\n").unwrap();
        run_git(&cwd, &["commit", "-qam", "drop a line"]);

        let page = commits(&cwd, 0, 10).unwrap();
        assert_eq!(page[0].subject, "drop a line");
        assert_eq!((page[0].additions, page[0].deletions), (0, 1));
        assert_eq!((page[1].additions, page[1].deletions), (2, 0));
        let nested = cwd.join("src");
        std::fs::create_dir(&nested).unwrap();
        run_git(&cwd, &["config", "diff.relative", "true"]);
        let history = commits(&nested, 0, 10).unwrap();
        assert_eq!(history[0].deletions, 1);
        assert_eq!(history[1].additions, 2);
        assert_eq!(commit(&nested, &page[0].sha).unwrap().deletions, 1);
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[test]
    fn commits_is_empty_before_the_first_commit() {
        let cwd = repository();
        assert!(commits(&cwd, 0, 10).unwrap().is_empty());
    }

    #[test]
    fn commit_resolves_full_and_abbreviated_shas() {
        let cwd = repository();
        std::fs::write(cwd.join("file.txt"), "one\ntwo\n").unwrap();
        run_git(&cwd, &["add", "file.txt"]);
        run_git(&cwd, &["commit", "-qm", "init"]);
        let listed = commits(&cwd, 0, 1).unwrap().remove(0);

        for sha in [&listed.sha, &listed.short_sha] {
            let entry = commit(&cwd, sha).unwrap();
            assert_eq!(entry.sha, listed.sha);
            assert_eq!(entry.subject, "init");
            assert_eq!(entry.author, "Test");
            assert_eq!((entry.additions, entry.deletions), (2, 0));
        }
    }

    /// A repository whose primary checkout is on `main` plus a linked
    /// worktree detached at the initial commit — the shape a task session
    /// lands from.
    fn land_repository() -> (PathBuf, PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("waku-git-panel-test-{}", uuid::Uuid::new_v4()));
        let repository = root.join("primary");
        std::fs::create_dir_all(&repository).unwrap();
        run_git(&repository, &["init", "-q", "-b", "main"]);
        run_git(&repository, &["config", "user.email", "test@example.com"]);
        run_git(&repository, &["config", "user.name", "Test"]);
        std::fs::write(repository.join("file.txt"), "base\n").unwrap();
        run_git(&repository, &["add", "file.txt"]);
        run_git(&repository, &["commit", "-qm", "init"]);
        let worktree = root.join("session");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
        (root, repository, worktree)
    }

    /// One commit on top of the worktree's HEAD.
    fn commit_in(cwd: &Path, name: &str, contents: &str) {
        std::fs::write(cwd.join(name), contents).unwrap();
        run_git(cwd, &["add", name]);
        run_git(cwd, &["commit", "-qm", "session work"]);
    }

    #[test]
    fn land_fast_forwards_the_base_inside_its_checkout() {
        let (root, repository, worktree) = land_repository();
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        let LandOutcome::Landed {
            base,
            commits,
            ahead,
        } = outcome
        else {
            panic!("expected Landed, got {outcome:?}");
        };
        assert_eq!(base, "main");
        assert_eq!(ahead, 1);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "session work");
        // The merge ran inside the primary checkout: its files moved too.
        assert!(repository.join("work.txt").exists());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            git_stdout(&worktree, &["rev-parse", "HEAD"]).unwrap()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_retries_a_locked_base_index() {
        let (root, repository, worktree) = land_repository();
        commit_in(&worktree, "work.txt", "session\n");
        let lock = repository.join(".git/index.lock");
        std::fs::write(&lock, "").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            std::fs::remove_file(lock).unwrap();
        });

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase);
        release.join().unwrap();
        assert!(matches!(
            outcome.unwrap(),
            LandOutcome::Landed { ahead: 1, .. }
        ));
        assert!(repository.join("work.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_fails_when_the_base_index_stays_locked() {
        let (root, repository, worktree) = land_repository();
        commit_in(&worktree, "work.txt", "session\n");
        let lock = repository.join(".git/index.lock");
        std::fs::write(&lock, "").unwrap();

        let started = std::time::Instant::now();
        let error = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap_err();
        assert!(started.elapsed() >= Duration::from_secs(5));
        assert!(
            error.to_string().contains("index.lock': File exists."),
            "{error}"
        );
        assert!(lock.exists());
        assert!(!repository.join("work.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_rebases_a_diverged_worktree_before_landing() {
        let (root, repository, worktree) = land_repository();
        std::fs::write(repository.join("base.txt"), "new base work\n").unwrap();
        run_git(&repository, &["add", "base.txt"]);
        run_git(&repository, &["commit", "-qm", "base advances"]);
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        let LandOutcome::Landed { commits, ahead, .. } = outcome else {
            panic!("expected Landed, got {outcome:?}");
        };
        assert_eq!(ahead, 1);
        assert_eq!(commits.len(), 1);
        assert!(worktree.join("base.txt").exists());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            git_stdout(&worktree, &["rev-parse", "HEAD"]).unwrap()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_reports_the_stopped_rebase_and_recovers_on_abort() {
        let (root, repository, worktree) = land_repository();
        std::fs::write(repository.join("file.txt"), "base changed\n").unwrap();
        run_git(&repository, &["commit", "-qam", "base changes"]);
        std::fs::write(worktree.join("file.txt"), "session changed\n").unwrap();
        run_git(&worktree, &["commit", "-qam", "session changes"]);

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            LandOutcome::Conflict {
                base: "main".to_owned(),
                in_progress: SyncInProgress::Rebase,
                files: vec!["file.txt".to_owned()],
            }
        );
        // Re-running while stopped reports the conflict again.
        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        assert!(matches!(outcome, LandOutcome::Conflict { .. }));

        abort_sync(&worktree).unwrap();
        assert_eq!(
            git_stdout(&worktree, &["status", "--porcelain"]).unwrap(),
            ""
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_after_a_continued_rebase_lands_instead_of_reconflicting() {
        let (root, repository, worktree) = land_repository();
        std::fs::write(repository.join("file.txt"), "base changed\n").unwrap();
        run_git(&repository, &["commit", "-qam", "base changes"]);
        std::fs::write(worktree.join("file.txt"), "session changed\n").unwrap();
        run_git(&worktree, &["commit", "-qam", "session changes"]);

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        assert!(matches!(outcome, LandOutcome::Conflict { .. }));

        // The Resolve in chat path: the agent resolves, continues, and the
        // rebase finishes — but REBASE_HEAD still resolves.
        std::fs::write(worktree.join("file.txt"), "resolved\n").unwrap();
        run_git(&worktree, &["add", "file.txt"]);
        run_git(
            &worktree,
            &["-c", "core.editor=true", "rebase", "--continue"],
        );
        assert!(ref_exists(&worktree, "REBASE_HEAD").unwrap());

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        let LandOutcome::Landed { commits, ahead, .. } = outcome else {
            panic!("expected Landed, got {outcome:?}");
        };
        assert_eq!(ahead, 1);
        assert_eq!(commits.len(), 1);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_merge_instead_lands_as_a_merge_commit() {
        let (root, repository, worktree) = land_repository();
        std::fs::write(repository.join("base.txt"), "new base work\n").unwrap();
        run_git(&repository, &["add", "base.txt"]);
        run_git(&repository, &["commit", "-qm", "base advances"]);
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = land(&worktree, Some("main"), PullStrategy::Merge).unwrap();
        let LandOutcome::Landed { commits, ahead, .. } = outcome else {
            panic!("expected Landed, got {outcome:?}");
        };
        // The merge commit plus the worktree's own commit land together.
        assert_eq!(ahead, 2);
        assert_eq!(commits.len(), 2);
        // The base fast-forwarded to a merge commit: two parents.
        git_stdout(&repository, &["rev-parse", "--verify", "main^2"]).unwrap();
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_moves_the_ref_when_the_base_is_not_checked_out() {
        let (root, repository, worktree) = land_repository();
        run_git(&repository, &["switch", "-q", "-c", "other"]);
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = land(&worktree, Some("main"), PullStrategy::Rebase).unwrap();
        assert!(matches!(outcome, LandOutcome::Landed { base, .. } if base == "main"));
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            git_stdout(&worktree, &["rev-parse", "HEAD"]).unwrap()
        );
        // The primary checkout stayed on `other`; no files moved there.
        assert_eq!(
            git_stdout(&repository, &["branch", "--show-current"]).unwrap(),
            "other"
        );
        assert!(!repository.join("work.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_preserves_an_external_move_of_an_unchecked_base() {
        let (root, repository, worktree) = land_repository();
        let expected = git_stdout(&repository, &["rev-parse", "main"]).unwrap();
        commit_in(&repository, "external.txt", "external\n");
        let moved = git_stdout(&repository, &["rev-parse", "main"]).unwrap();
        run_git(&repository, &["switch", "-q", "-c", "other"]);
        commit_in(&worktree, "work.txt", "session\n");

        assert!(fast_forward_base(&worktree, "main", &expected).is_err());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            moved
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn concurrent_lands_share_the_worktree_repository_queue() {
        let (root, repository, worktree) = land_repository();
        let other = root.join("other-worktree");
        run_git(
            &repository,
            &["worktree", "add", "-q", "--detach", other.to_str().unwrap()],
        );
        commit_in(&worktree, "a.txt", "a\n");
        commit_in(&other, "b.txt", "b\n");
        let nested = other.join("nested");
        std::fs::create_dir(&nested).unwrap();
        #[cfg(unix)]
        let first_cwd = {
            let alias = root.join("worktree-alias");
            std::os::unix::fs::symlink(&worktree, &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let first_cwd = worktree.clone();
        let start = std::sync::Arc::new(std::sync::Barrier::new(3));
        let jobs = [first_cwd, nested].map(|cwd| {
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                land(&cwd, Some("main"), PullStrategy::Rebase).unwrap()
            })
        });
        start.wait();
        for job in jobs {
            assert!(matches!(job.join().unwrap(), LandOutcome::Landed { .. }));
        }
        assert!(repository.join("a.txt").exists());
        assert!(repository.join("b.txt").exists());
        assert_eq!(
            git_stdout(&repository, &["status", "--porcelain"]).unwrap(),
            ""
        );
        assert!(matches!(
            land(&worktree, Some("main"), PullStrategy::Rebase).unwrap(),
            LandOutcome::AlreadyLanded { .. }
        ));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_refuses_a_dirty_diverged_checkout() {
        let (root, repository, worktree) = land_repository();
        std::fs::write(repository.join("base.txt"), "new base work\n").unwrap();
        run_git(&repository, &["add", "base.txt"]);
        run_git(&repository, &["commit", "-qm", "base advances"]);
        commit_in(&worktree, "work.txt", "session\n");
        std::fs::write(worktree.join("file.txt"), "uncommitted\n").unwrap();

        assert!(land(&worktree, Some("main"), PullStrategy::Rebase).is_err());
        // Untracked files never block: dropping the tracked change lands.
        run_git(&worktree, &["checkout", "--", "file.txt"]);
        std::fs::write(worktree.join("scratch.txt"), "untracked\n").unwrap();
        assert!(matches!(
            land(&worktree, Some("main"), PullStrategy::Rebase).unwrap(),
            LandOutcome::Landed { .. }
        ));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn land_reports_already_landed_when_there_is_nothing_to_land() {
        let (root, _repository, worktree) = land_repository();
        assert_eq!(
            land(&worktree, Some("main"), PullStrategy::Rebase).unwrap(),
            LandOutcome::AlreadyLanded {
                base: "main".to_owned()
            }
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn inspect_reports_the_land_target_only_when_ahead() {
        let (root, repository, worktree) = land_repository();
        // The primary checkout is on the base itself — no target.
        assert_eq!(
            inspect(&repository, None).unwrap().unwrap().land_target,
            None
        );
        commit_in(&worktree, "work.txt", "session\n");
        let snapshot = inspect(&worktree, Some("main")).unwrap().unwrap();
        assert_eq!(
            snapshot.land_target,
            Some(LandTarget {
                branch: "main".to_owned(),
                ahead: 1,
            })
        );
        std::fs::remove_dir_all(root).ok();
    }

    /// Give the repository a `feature` branch one commit ahead of the
    /// init commit `main` and the detached worktree still sit on.
    fn feature_branch(repository: &Path) {
        run_git(repository, &["switch", "-q", "-c", "feature"]);
        std::fs::write(repository.join("feature.txt"), "feature work\n").unwrap();
        run_git(repository, &["add", "feature.txt"]);
        run_git(repository, &["commit", "-qm", "feature advances"]);
        run_git(repository, &["switch", "-q", "main"]);
    }

    #[test]
    fn rebase_onto_replays_only_the_session_commits() {
        let (root, repository, worktree) = land_repository();
        feature_branch(&repository);
        let main_tip = git_stdout(&repository, &["rev-parse", "main"]).unwrap();
        commit_in(&worktree, "work.txt", "session\n");

        let outcome =
            rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            RebaseOutcome::Rebased {
                base: "feature".to_owned()
            }
        );
        // HEAD sits on the new base with the session commit replayed on
        // top; the old base never moved.
        assert!(worktree.join("feature.txt").exists());
        run_git(
            &worktree,
            &["merge-base", "--is-ancestor", "feature", "HEAD"],
        );
        assert_eq!(
            git_stdout(&worktree, &["log", "-1", "--format=%s"]).unwrap(),
            "session work"
        );
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            main_tip
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rebase_onto_falls_back_to_the_merge_base() {
        let (root, repository, worktree) = land_repository();
        feature_branch(&repository);
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = rebase_onto(&worktree, "feature", None, PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            RebaseOutcome::Rebased {
                base: "feature".to_owned()
            }
        );
        run_git(
            &worktree,
            &["merge-base", "--is-ancestor", "feature", "HEAD"],
        );
        assert_eq!(
            git_stdout(&worktree, &["log", "-1", "--format=%s"]).unwrap(),
            "session work"
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rebase_onto_reports_the_stopped_rebase_and_recovers_on_abort() {
        let (root, repository, worktree) = land_repository();
        run_git(&repository, &["switch", "-q", "-c", "feature"]);
        std::fs::write(repository.join("file.txt"), "feature changed\n").unwrap();
        run_git(&repository, &["commit", "-qam", "feature changes"]);
        run_git(&repository, &["switch", "-q", "main"]);
        std::fs::write(worktree.join("file.txt"), "session changed\n").unwrap();
        run_git(&worktree, &["commit", "-qam", "session changes"]);

        let outcome =
            rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            RebaseOutcome::Conflict {
                base: "feature".to_owned(),
                in_progress: SyncInProgress::Rebase,
                files: vec!["file.txt".to_owned()],
            }
        );
        // Re-running while stopped reports the conflict again.
        let outcome =
            rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).unwrap();
        assert!(matches!(outcome, RebaseOutcome::Conflict { .. }));

        abort_sync(&worktree).unwrap();
        assert_eq!(
            git_stdout(&worktree, &["status", "--porcelain"]).unwrap(),
            ""
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rebase_onto_merges_the_new_base_in_instead() {
        let (root, repository, worktree) = land_repository();
        feature_branch(&repository);
        commit_in(&worktree, "work.txt", "session\n");

        let outcome = rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Merge).unwrap();
        assert_eq!(
            outcome,
            RebaseOutcome::Rebased {
                base: "feature".to_owned()
            }
        );
        // The merge commit carries two parents: the session tip and
        // `feature` — and the session's own commit still landed.
        git_stdout(&worktree, &["rev-parse", "--verify", "HEAD^2"]).unwrap();
        assert!(worktree.join("feature.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rebase_onto_refuses_a_dirty_worktree_and_an_unknown_base() {
        let (root, repository, worktree) = land_repository();
        feature_branch(&repository);
        commit_in(&worktree, "work.txt", "session\n");
        std::fs::write(worktree.join("file.txt"), "uncommitted\n").unwrap();

        assert!(rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).is_err());
        // Untracked files never block: dropping the tracked change moves.
        run_git(&worktree, &["checkout", "--", "file.txt"]);
        std::fs::write(worktree.join("scratch.txt"), "untracked\n").unwrap();
        assert!(matches!(
            rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).unwrap(),
            RebaseOutcome::Rebased { .. }
        ));

        assert!(rebase_onto(&worktree, "missing", None, PullStrategy::Rebase).is_err());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn rebase_onto_reports_rebased_when_the_base_is_already_contained() {
        let (root, repository, worktree) = land_repository();
        feature_branch(&repository);
        run_git(&worktree, &["merge", "-q", "--no-edit", "feature"]);

        let outcome =
            rebase_onto(&worktree, "feature", Some("main"), PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            RebaseOutcome::Rebased {
                base: "feature".to_owned()
            }
        );
        std::fs::remove_dir_all(root).ok();
    }

    /// A repository with a bare `origin` remote and `main` tracking
    /// `origin/main` — the shape a landed session pushes from. Returns
    /// (root, primary checkout, bare remote).
    fn remote_repository() -> (PathBuf, PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("waku-git-panel-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let remote = root.join("remote.git");
        run_git(
            &root,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        let repository = root.join("primary");
        run_git(
            &root,
            &["init", "-q", "-b", "main", repository.to_str().unwrap()],
        );
        run_git(&repository, &["config", "user.email", "test@example.com"]);
        run_git(&repository, &["config", "user.name", "Test"]);
        std::fs::write(repository.join("file.txt"), "base\n").unwrap();
        run_git(&repository, &["add", "file.txt"]);
        run_git(&repository, &["commit", "-qm", "init"]);
        run_git(
            &repository,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run_git(&repository, &["push", "-q", "-u", "origin", "main"]);
        (root, repository, remote)
    }

    /// A clone of `remote` one commit ahead of it — the other writer that
    /// moves the upstream.
    fn remote_writer(root: &Path, remote: &Path) -> PathBuf {
        let other = root.join("other");
        run_git(
            root,
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        run_git(&other, &["config", "user.email", "test@example.com"]);
        run_git(&other, &["config", "user.name", "Test"]);
        commit_in(&other, "remote.txt", "remote work\n");
        run_git(&other, &["push", "-q", "origin", "main"]);
        other
    }

    #[test]
    fn base_push_state_reports_the_upstream_and_divergence() {
        let (root, repository, remote) = remote_repository();
        let state = base_push_state(&repository, "main").unwrap();
        assert_eq!(state.upstream.as_deref(), Some("origin/main"));
        assert_eq!(state.ahead, Some(0));
        assert_eq!(state.behind, Some(0));

        commit_in(&repository, "work.txt", "session\n");
        let state = base_push_state(&repository, "main").unwrap();
        assert_eq!(state.ahead, Some(1));
        assert_eq!(state.behind, Some(0));

        // Another writer moves the upstream: fetched, the base reads
        // diverged both ways.
        let _other = remote_writer(&root, &remote);
        run_git(&repository, &["fetch", "-q", "origin"]);
        let state = base_push_state(&repository, "main").unwrap();
        assert_eq!(state.ahead, Some(1));
        assert_eq!(state.behind, Some(1));

        // A branch that tracks nothing reports no upstream; a branch that
        // does not exist reads the same way.
        run_git(&repository, &["branch", "loose"]);
        assert_eq!(
            base_push_state(&repository, "loose").unwrap().upstream,
            None
        );
        assert_eq!(
            base_push_state(&repository, "missing").unwrap().upstream,
            None
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn fetch_upstream_refreshes_the_remote_tracking_ref() {
        let (root, repository, remote) = remote_repository();
        // Another writer moves the upstream; until a fetch, the divergence
        // read still reports nothing behind.
        let _other = remote_writer(&root, &remote);
        assert_eq!(
            base_push_state(&repository, "main").unwrap().behind,
            Some(0)
        );
        assert!(fetch_upstream(&repository, "main").unwrap());
        assert_eq!(
            base_push_state(&repository, "main").unwrap().behind,
            Some(1)
        );

        // A branch tracking nothing — or a local branch — has no remote to
        // ask, and reports that nothing was fetched.
        run_git(&repository, &["branch", "loose"]);
        assert!(!fetch_upstream(&repository, "loose").unwrap());
        // Point the checked-out branch's upstream at a local branch: the
        // remote config becomes `.`, and there is still nothing to fetch.
        run_git(&repository, &["branch", "--set-upstream-to", "loose"]);
        assert!(!fetch_upstream(&repository, "main").unwrap());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn push_base_pushes_a_base_owned_by_another_checkout() {
        let (root, repository, _remote) = remote_repository();
        let worktree = root.join("session");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
        commit_in(&repository, "work.txt", "landed\n");

        let outcome = push_base(&worktree, "main").unwrap();
        assert_eq!(
            outcome,
            PushBaseOutcome::Pushed {
                base: "main".to_owned(),
                upstream: "origin/main".to_owned()
            }
        );
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "main"]).unwrap(),
            git_stdout(&repository, &["rev-parse", "origin/main"]).unwrap()
        );
        // The follow-up read sees the base caught up; a second push is a
        // no-op.
        assert_eq!(base_push_state(&repository, "main").unwrap().ahead, Some(0));
        assert!(matches!(
            push_base(&worktree, "main").unwrap(),
            PushBaseOutcome::UpToDate { .. }
        ));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn push_base_pushes_by_refspec_when_no_checkout_owns_the_base() {
        let (root, repository, _remote) = remote_repository();
        // A branch ahead of origin that no checkout owns — and whose remote
        // ref has never been fetched, so `ahead` cannot be counted.
        run_git(&repository, &["switch", "-q", "-c", "feature"]);
        commit_in(&repository, "feature.txt", "feature\n");
        run_git(&repository, &["switch", "-q", "main"]);
        run_git(&repository, &["config", "branch.feature.remote", "origin"]);
        run_git(
            &repository,
            &["config", "branch.feature.merge", "refs/heads/feature"],
        );

        let state = base_push_state(&repository, "feature").unwrap();
        assert_eq!(state.upstream.as_deref(), Some("origin/feature"));
        assert_eq!(state.ahead, None);

        let outcome = push_base(&repository, "feature").unwrap();
        assert!(matches!(outcome, PushBaseOutcome::Pushed { .. }));
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "feature"]).unwrap(),
            git_stdout(&repository, &["rev-parse", "origin/feature"]).unwrap()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn push_base_reports_no_upstream() {
        let (root, repository, _remote) = remote_repository();
        run_git(&repository, &["branch", "loose"]);
        assert_eq!(
            push_base(&repository, "loose").unwrap(),
            PushBaseOutcome::NoUpstream {
                base: "loose".to_owned()
            }
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn push_base_reports_rejected_when_the_remote_moved() {
        let (root, repository, remote) = remote_repository();
        remote_writer(&root, &remote);
        // The local base advanced too — a real divergence — and the fetch
        // makes `origin/main` resolve locally.
        commit_in(&repository, "local.txt", "local work\n");
        run_git(&repository, &["fetch", "-q", "origin"]);

        let outcome = push_base(&repository, "main").unwrap();
        let PushBaseOutcome::Rejected { message, .. } = outcome else {
            panic!("expected Rejected, got {outcome:?}");
        };
        assert!(message.contains("rejected") || message.contains("fetch first"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn manual_pull_eligibility_requires_a_clean_strictly_behind_checkout() {
        let (root, repository, remote) = remote_repository();
        assert!(!can_pull_clean_behind(&repository).unwrap());
        remote_writer(&root, &remote);
        run_git(&repository, &["fetch", "-q", "origin"]);
        assert!(
            crate::git_branch::inspect(&repository)
                .unwrap()
                .unwrap()
                .can_pull
        );

        // Even an empty untracked file must hide the suggestion: line
        // counts alone cannot establish a clean checkout.
        std::fs::write(repository.join("untracked"), "").unwrap();
        assert!(!can_pull_clean_behind(&repository).unwrap());
        std::fs::remove_file(repository.join("untracked")).unwrap();
        std::fs::write(repository.join("file.txt"), "dirty\n").unwrap();
        assert!(!can_pull_clean_behind(&repository).unwrap());
        run_git(&repository, &["add", "file.txt"]);
        assert!(!can_pull_clean_behind(&repository).unwrap());
        run_git(&repository, &["reset", "--hard", "HEAD"]);
        for state in [
            "index.lock",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_START",
            "MERGE_HEAD",
        ] {
            let path = repository.join(".git").join(state);
            std::fs::write(
                &path,
                git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap(),
            )
            .unwrap();
            assert!(!can_pull_clean_behind(&repository).unwrap(), "{state}");
            std::fs::remove_file(path).unwrap();
        }
        let rebase = repository.join(".git/rebase-merge");
        std::fs::create_dir(&rebase).unwrap();
        assert!(!can_pull_clean_behind(&repository).unwrap());
        std::fs::remove_dir(rebase).unwrap();
        assert!(can_pull_clean_behind(&repository).unwrap());

        run_git(&repository, &["checkout", "--detach", "HEAD"]);
        assert!(!can_pull_clean_behind(&repository).unwrap());
        run_git(&repository, &["checkout", "main"]);
        run_git(&repository, &["branch", "--unset-upstream"]);
        assert!(!can_pull_clean_behind(&repository).unwrap());
        run_git(
            &repository,
            &["branch", "--set-upstream-to=origin/main", "main"],
        );
        assert!(can_pull_clean_behind(&repository).unwrap());

        commit_in(&repository, "local.txt", "local work\n");
        assert!(!can_pull_clean_behind(&repository).unwrap());
        let head = git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap();
        assert!(pull_clean_behind(&repository).is_err());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap(),
            head
        );
        assert!(sync_in_progress(&repository).unwrap().is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn manual_pull_rechecks_then_fast_forwards_without_autostash_or_rebase() {
        let (root, repository, remote) = remote_repository();
        remote_writer(&root, &remote);
        run_git(&repository, &["fetch", "-q", "origin"]);
        assert!(can_pull_clean_behind(&repository).unwrap());
        let head = git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap();
        run_git(&repository, &["config", "pull.rebase", "true"]);
        run_git(&repository, &["config", "branch.main.rebase", "true"]);
        run_git(&repository, &["config", "rebase.autostash", "true"]);
        std::fs::write(repository.join("file.txt"), "new local edit\n").unwrap();
        assert!(pull_clean_behind(&repository).is_err());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap(),
            head
        );
        assert_eq!(
            std::fs::read_to_string(repository.join("file.txt")).unwrap(),
            "new local edit\n"
        );
        run_git(&repository, &["checkout", "--", "file.txt"]);
        assert_eq!(pull_clean_behind(&repository).unwrap(), PullOutcome::Clean);
        assert!(repository.join("remote.txt").exists());
        assert!(!can_pull_clean_behind(&repository).unwrap());
        assert!(sync_in_progress(&repository).unwrap().is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn manual_pull_refuses_remote_divergence_discovered_during_fetch() {
        let (root, repository, remote) = remote_repository();
        let other = remote_writer(&root, &remote);
        run_git(&repository, &["fetch", "-q", "origin"]);
        assert!(can_pull_clean_behind(&repository).unwrap());
        let head = git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap();
        // The snapshot is eligible, but a force-push replaces the upstream
        // before the user clicks. Fetch may update refs, never local history.
        run_git(&other, &["checkout", "--orphan", "replacement"]);
        commit_in(&other, "replacement.txt", "replacement history\n");
        run_git(&other, &["push", "-q", "--force", "origin", "HEAD:main"]);
        assert!(pull_clean_behind(&repository).is_err());
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap(),
            head
        );
        assert_eq!(
            std::fs::read_to_string(repository.join("file.txt")).unwrap(),
            "base\n"
        );
        assert!(sync_in_progress(&repository).unwrap().is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn pull_reports_up_to_date_without_integrating() {
        let (root, repository, _remote) = remote_repository();
        // A dirty tree makes `git pull --rebase` refuse outright — with
        // nothing upstream to take, the pull never gets that far.
        std::fs::write(repository.join("file.txt"), "uncommitted\n").unwrap();

        let outcome = pull(&repository, PullStrategy::Rebase).unwrap();
        assert_eq!(
            outcome,
            PullOutcome::UpToDate {
                upstream: "origin/main".to_owned()
            }
        );
        // No integration ran: the edit is still there and nothing is
        // in progress.
        assert_eq!(
            git_stdout(&repository, &["status", "--porcelain"]).unwrap(),
            " M file.txt"
        );
        assert!(sync_in_progress(&repository).unwrap().is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn pull_fetches_then_integrates_upstream_commits() {
        let (root, repository, remote) = remote_repository();
        // Another writer moves the upstream after the clone — the stale
        // tracking ref alone would read nothing behind.
        remote_writer(&root, &remote);

        let outcome = pull(&repository, PullStrategy::Merge).unwrap();
        assert_eq!(outcome, PullOutcome::Clean);
        assert!(repository.join("remote.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn sync_base_pulls_inside_the_owning_checkout() {
        let (root, repository, remote) = remote_repository();
        let worktree = root.join("session");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
        remote_writer(&root, &remote);

        // The pull runs in the primary checkout that owns `main` even
        // though the request came from the worktree. `git worktree list`
        // reports canonicalized paths — /var resolves to /private/var.
        let (checkout, outcome) = sync_base(&worktree, "main", PullStrategy::Merge).unwrap();
        assert_eq!(
            dunce::canonicalize(&checkout).unwrap(),
            dunce::canonicalize(&repository).unwrap()
        );
        assert_eq!(outcome, PullOutcome::Clean);
        assert!(repository.join("remote.txt").exists());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn sync_base_fails_when_no_checkout_owns_the_base() {
        let (root, repository, _remote) = remote_repository();
        run_git(&repository, &["branch", "unowned"]);
        let error = sync_base(&repository, "unowned", PullStrategy::Rebase).unwrap_err();
        assert!(error.to_string().contains("not checked out"));
        std::fs::remove_dir_all(root).ok();
    }
}
