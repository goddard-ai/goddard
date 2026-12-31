//! Daemon-owned Git branch discovery and checkout operations.
//!
//! Every function in this module performs process I/O. Callers must run them
//! from the background executor; render paths consume only the cached
//! [`BranchSnapshot`] values they return.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Output;

#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt as _;

use crate::process::GitCommand as _;
use anyhow::{Context as _, anyhow, bail};
const MAX_UNTRACKED_FILES: usize = 2_048;
const MAX_UNTRACKED_FILE_BYTES: u64 = 8 * 1_024 * 1_024;
const MAX_UNTRACKED_TOTAL_BYTES: u64 = 32 * 1_024 * 1_024;
const BINARY_PROBE_BYTES: usize = 8_000;

pub use waku_protocol::git::{
    BranchEntry, BranchMetadata, BranchSnapshot, BranchUpstreamSnapshot, RemoteFileRef,
    UpstreamStatus,
};

/// Inspect branch metadata, upstream divergence, and worktree change counts.
/// Use [`inspect_metadata`] for branch pickers that need no counts.
pub fn inspect(cwd: &Path) -> anyhow::Result<Option<BranchSnapshot>> {
    crate::process::with_deadline(
        std::time::Instant::now() + crate::process::READ_TIMEOUT,
        || inspect_inner(cwd),
    )
}

fn inspect_inner(cwd: &Path) -> anyhow::Result<Option<BranchSnapshot>> {
    let Some(metadata) = inspect_metadata(cwd)? else {
        return Ok(None);
    };
    let upstream = upstream_status(cwd);
    let (additions, deletions) = worktree_line_counts(&metadata.repository)?;
    Ok(Some(BranchSnapshot {
        repository: metadata.repository,
        current: metadata.current,
        detached_head: metadata.detached_head,
        default_branch: metadata.default_branch,
        remote_default: metadata.remote_default,
        origin_url: metadata.origin_url,
        upstream,
        branches: metadata.branches,
        additions,
        deletions,
        can_pull: crate::git_panel::can_pull_clean_behind(cwd).unwrap_or(false),
    }))
}

pub(crate) fn repository_root(cwd: &Path) -> anyhow::Result<Option<PathBuf>> {
    let repository_output = crate::command_env::search_path_command("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if !repository_output.status.success() {
        return Ok(None);
    }
    // Preserve whitespace that belongs to the checkout directory's name.
    let root = std::str::from_utf8(&repository_output.stdout)?;
    let repository = PathBuf::from(root.strip_suffix('\n').unwrap_or(root));
    Ok(Some(dunce::canonicalize(&repository).unwrap_or(repository)))
}

fn branch_identity(cwd: &Path) -> anyhow::Result<(Option<String>, Option<String>)> {
    let current =
        optional_stdout(cwd, &["branch", "--show-current"])?.filter(|branch| !branch.is_empty());
    let detached_head = if current.is_none() {
        Some(git_stdout(cwd, &["rev-parse", "--short", "HEAD"])?).filter(|head| !head.is_empty())
    } else {
        None
    };
    Ok((current, detached_head))
}

/// Inspect local branches and which worktree, if any, currently owns each.
/// Does not inspect worktree contents or traverse commit history.
/// `Ok(None)` means `cwd` is not inside a Git repository.
pub fn inspect_metadata(cwd: &Path) -> anyhow::Result<Option<BranchMetadata>> {
    crate::process::with_deadline(
        std::time::Instant::now() + crate::process::READ_TIMEOUT,
        || inspect_metadata_inner(cwd, false),
    )
}

/// Resolve the checkout identity for a label without enumerating refs or
/// reading remotes. The other branch metadata fields are absent.
pub fn inspect_identity(cwd: &Path) -> anyhow::Result<Option<BranchMetadata>> {
    crate::process::with_deadline(
        std::time::Instant::now() + crate::process::READ_TIMEOUT,
        || inspect_metadata_inner(cwd, true),
    )
}

fn inspect_metadata_inner(cwd: &Path, identity_only: bool) -> anyhow::Result<Option<BranchMetadata>> {
    let Some(repository) = repository_root(cwd)? else {
        return Ok(None);
    };
    let (current, detached_head) = branch_identity(cwd)?;
    if identity_only {
        return Ok(Some(BranchMetadata {
            repository,
            current,
            detached_head,
            default_branch: None,
            remote_default: None,
            origin_url: None,
            branches: Vec::new(),
        }));
    }

    // `%(worktreepath)` is empty for an available branch and points at the
    // owning checkout otherwise. A NUL separates it from the branch name so
    // paths containing spaces need no shell-style decoding.
    // `%(committerdate:unix)` is the tip commit's committer date — the
    // picker's "last committed" recency signal.
    let refs = git_stdout(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname:short)%00%(worktreepath)%00%(committerdate:unix)",
            "refs/heads",
        ],
    )?;
    let mut branches = refs
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\0');
            let name = fields.next()?;
            let worktree_path = fields.next().unwrap_or("");
            let last_commit_at = fields.next().and_then(|raw| raw.parse::<u64>().ok());
            if name.is_empty() {
                return None;
            }
            let checked_out_elsewhere = if worktree_path.is_empty() {
                false
            } else {
                let worktree_path = PathBuf::from(worktree_path);
                let worktree_path = dunce::canonicalize(&worktree_path).unwrap_or(worktree_path);
                worktree_path != repository
            };
            Some(BranchEntry {
                name: name.to_owned(),
                checked_out_elsewhere,
                last_commit_at,
            })
        })
        .collect::<Vec<_>>();

    branches.sort_by(|left, right| {
        let left_current = current.as_deref() == Some(left.name.as_str());
        let right_current = current.as_deref() == Some(right.name.as_str());
        right_current
            .cmp(&left_current)
            .then_with(|| left.name.cmp(&right.name))
    });

    let remote_default = optional_stdout(
        cwd,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )?
    .and_then(|branch| branch.strip_prefix("origin/").map(str::to_owned));
    let default_branch = remote_default
        .clone()
        .filter(|branch| branches.iter().any(|entry| entry.name == *branch))
        .or_else(|| current.clone());
    let origin_url = remote_url(cwd, "origin")?;

    Ok(Some(BranchMetadata {
        repository,
        current,
        detached_head,
        default_branch,
        remote_default,
        origin_url,
        branches,
    }))
}

/// Inspect upstream divergence and checkout identity without reading worktree
/// changes or enumerating every local branch.
pub fn inspect_upstream(cwd: &Path) -> anyhow::Result<Option<BranchUpstreamSnapshot>> {
    crate::process::with_deadline(
        std::time::Instant::now() + crate::process::READ_TIMEOUT,
        || inspect_upstream_inner(cwd),
    )
}

fn inspect_upstream_inner(cwd: &Path) -> anyhow::Result<Option<BranchUpstreamSnapshot>> {
    if repository_root(cwd)?.is_none() {
        return Ok(None);
    }
    let (current, detached_head) = branch_identity(cwd)?;
    Ok(Some(BranchUpstreamSnapshot {
        current,
        detached_head,
        upstream: upstream_status(cwd),
    }))
}

/// The checked-out branch's upstream short name (e.g. `origin/main`), or
/// `None` for a detached HEAD or a branch with no upstream configured.
fn upstream_name(cwd: &Path) -> Option<String> {
    crate::command_env::search_path_command("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ])
        .current_dir(cwd)
        .git_read_output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The checked-out branch's upstream and its divergence from it. `None` for
/// a detached HEAD or a branch with no upstream configured; a probe failure
/// also degrades to `None` rather than failing the whole inspect.
pub fn upstream_status(cwd: &Path) -> Option<UpstreamStatus> {
    let name = upstream_name(cwd)?;
    // `--left-right --count @{upstream}...HEAD` reports the upstream-only
    // count first — how far the checkout trails — then the HEAD-only count.
    let counts = crate::command_env::search_path_command("git")
        .args(["rev-list", "--left-right", "--count", "@{upstream}...HEAD"])
        .current_dir(cwd)
        .git_read_output()
        .ok()
        .filter(|output| output.status.success())?;
    let counts = String::from_utf8_lossy(&counts.stdout);
    let mut parts = counts.split_whitespace();
    let behind = parts.next().and_then(|part| part.parse::<u64>().ok())?;
    let ahead = parts.next().and_then(|part| part.parse::<u64>().ok())?;
    Some(UpstreamStatus {
        name,
        ahead,
        behind,
    })
}

/// Whether `path` exists on an `origin` remote-tracking ref — i.e. the
/// remote can serve it, as of the last fetch. `Ok(None)` outside a
/// repository or when no `origin` ref carries the file: untracked,
/// uncommitted, or only in unpushed commits. Returns the `blob/` URL
/// ingredients (ref segment + repo-relative path), not a verdict.
pub fn remote_file(cwd: &Path, path: &str) -> anyhow::Result<Option<RemoteFileRef>> {
    // `ls-files --full-name` reports the index path repo-root-relative —
    // the blob URL's trailing segment — and doubles as the untracked
    // filter: a path the index has never seen cannot sit in any commit.
    // `:(literal)` keeps glob characters in the name from expanding.
    let listed = crate::command_env::search_path_command("git")
        .args([
            "ls-files",
            "--full-name",
            "-z",
            "--error-unmatch",
            "--",
            &format!(":(literal){path}"),
        ])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if !listed.status.success() {
        return Ok(None);
    }
    let repo_path = listed
        .stdout
        .split(|byte| *byte == 0)
        .next()
        .map(|raw| path_from_git_bytes(raw).to_string_lossy().into_owned())
        .filter(|name| !name.is_empty());
    let Some(repo_path) = repo_path else {
        return Ok(None);
    };

    // Pick the ref the blob URL should name, most specific first:
    // 1. The branch's upstream — only `origin/` names map to the origin
    //    remote's repo; a foreign upstream means the branch may not exist
    //    there at all.
    // 2. `refs/remotes/origin/<current>` — the branch is on the remote but
    //    tracks nothing.
    // 3. A pushed detached HEAD — some `origin` ref contains the commit,
    //    so the full SHA resolves.
    let candidate = upstream_name(cwd)
        .and_then(|name| {
            name.strip_prefix("origin/")
                .map(|branch| (format!("refs/remotes/origin/{branch}"), branch.to_owned()))
        })
        .or_else(|| {
            let current = optional_stdout(cwd, &["branch", "--show-current"])
                .ok()
                .flatten()
                .filter(|branch| !branch.is_empty())?;
            let refname = format!("refs/remotes/origin/{current}");
            let exists = crate::command_env::search_path_command("git")
                .args(["rev-parse", "--verify", "--quiet", &refname])
                .current_dir(cwd)
                .git_read_output()
                .ok()?
                .status
                .success();
            exists.then(|| (refname, current))
        })
        .or_else(|| {
            let current = optional_stdout(cwd, &["branch", "--show-current"])
                .ok()
                .flatten()
                .filter(|branch| !branch.is_empty());
            if current.is_some() {
                return None;
            }
            let contained = crate::command_env::search_path_command("git")
                .args(["for-each-ref", "--contains", "HEAD", "refs/remotes/origin"])
                .current_dir(cwd)
                .git_read_output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| !output.stdout.is_empty())
                .unwrap_or(false);
            if !contained {
                return None;
            }
            let sha = optional_stdout(cwd, &["rev-parse", "HEAD"])
                .ok()
                .flatten()?;
            Some((sha.clone(), sha))
        });
    let Some((refname, reference)) = candidate else {
        return Ok(None);
    };

    // Full refname in the check: a short `origin/foo` is ambiguous if a
    // local branch shares the name. Require a blob — a path that resolves
    // to a tree is a directory the file button never targets.
    let object_type = crate::command_env::search_path_command("git")
        .args(["cat-file", "-t", &format!("{refname}:{repo_path}")])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if !object_type.status.success()
        || String::from_utf8_lossy(&object_type.stdout).trim() != "blob"
    {
        return Ok(None);
    }

    Ok(Some(RemoteFileRef {
        reference,
        path: repo_path,
    }))
}

/// The fetch URL for `remote`, `None` when the remote is not configured.
/// `git remote get-url` exits 2 for a missing remote rather than 1, so this
/// cannot share `optional_stdout`'s exit-code handling.
pub fn remote_url(cwd: &Path, remote: &str) -> anyhow::Result<Option<String>> {
    let output = crate::command_env::search_path_command("git")
        .args(["remote", "get-url", remote])
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|url| !url.is_empty()),
    )
}

fn worktree_line_counts(cwd: &Path) -> anyhow::Result<(u64, u64)> {
    let output = crate::command_env::search_path_command("git")
        .args(["diff", "--numstat", "HEAD", "--"])
        .current_dir(cwd)
        .git_read_output()
        .context("could not read worktree line counts")?;
    // HEAD may not exist yet in a newly initialized checkout.
    let tracked = if output.status.success() {
        numstat_line_counts(&output.stdout)
    } else {
        (0, 0)
    };
    Ok((
        tracked.0.saturating_add(untracked_line_additions(cwd)?),
        tracked.1,
    ))
}

fn numstat_line_counts(output: &[u8]) -> (u64, u64) {
    String::from_utf8_lossy(output)
        .lines()
        .fold((0, 0), |(additions, deletions), line| {
            let mut fields = line.splitn(3, '\t');
            let added = fields.next().and_then(|value| value.parse::<u64>().ok());
            let deleted = fields.next().and_then(|value| value.parse::<u64>().ok());
            match (added, deleted) {
                (Some(added), Some(deleted)) => (
                    additions.saturating_add(added),
                    deletions.saturating_add(deleted),
                ),
                // Binary files are reported as `-\t-` and have no line count.
                _ => (additions, deletions),
            }
        })
}

/// `git diff --numstat` deliberately omits untracked files. Count their text
/// lines as additions so the compact status agrees with the Uncommitted review
/// source that opens when it is clicked. Bounds keep generated trees from
/// turning a background metadata refresh into unbounded work.
fn untracked_line_additions(repository: &Path) -> anyhow::Result<u64> {
    let output = crate::command_env::search_path_command("git")
        .args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "--full-name",
            "-z",
            "--",
        ])
        .current_dir(repository)
        .git_read_output()
        .context("could not list untracked files")?;
    if !output.status.success() {
        bail!(
            "could not list untracked files: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut remaining_bytes = MAX_UNTRACKED_TOTAL_BYTES;
    let mut additions = 0_u64;
    for path in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .take(MAX_UNTRACKED_FILES)
    {
        if remaining_bytes == 0 {
            break;
        }
        let path = repository.join(path_from_git_bytes(path));
        let (lines, bytes_read) =
            untracked_text_line_count(&path, remaining_bytes.min(MAX_UNTRACKED_FILE_BYTES));
        additions = additions.saturating_add(lines);
        remaining_bytes = remaining_bytes.saturating_sub(bytes_read);
    }
    Ok(additions)
}

fn untracked_text_line_count(path: &Path, maximum_bytes: u64) -> (u64, u64) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if metadata.file_type().is_symlink() {
        return (1, 0);
    }
    if !metadata.is_file() || metadata.len() > maximum_bytes {
        return (0, 0);
    }

    let Ok(file) = fs::File::open(path) else {
        return (0, 0);
    };
    let mut content = Vec::with_capacity(metadata.len() as usize);
    if file
        .take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut content)
        .is_err()
    {
        return (0, 0);
    }
    let bytes_read = content.len() as u64;
    if bytes_read > maximum_bytes || content[..content.len().min(BINARY_PROBE_BYTES)].contains(&0) {
        return (0, bytes_read);
    }
    if content.is_empty() {
        return (0, 0);
    }
    let newline_count = content.iter().filter(|byte| **byte == b'\n').count() as u64;
    let trailing_line = u64::from(content.last() != Some(&b'\n'));
    (newline_count.saturating_add(trailing_line), bytes_read)
}

#[cfg(unix)]
fn path_from_git_bytes(path: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(path.to_vec()))
}

#[cfg(not(unix))]
fn path_from_git_bytes(path: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(path).into_owned())
}

pub fn checkout(cwd: &Path, branch: &str) -> anyhow::Result<BranchSnapshot> {
    let output = crate::command_env::search_path_command("git")
        .args(["switch", "--"])
        .arg(branch)
        .current_dir(cwd)
        .git_mutation_output()
        .context("failed to execute git switch")?;
    if !output.status.success() {
        bail!("{}", command_error(&output));
    }
    inspect(cwd)?.ok_or_else(|| anyhow!("the workspace is no longer a Git repository"))
}

pub fn create_and_checkout(cwd: &Path, branch: &str) -> anyhow::Result<BranchSnapshot> {
    let branch = branch.trim();
    if branch.is_empty() {
        bail!("enter a branch name");
    }
    let validation = crate::command_env::search_path_command("git")
        .args(["check-ref-format", "--branch"])
        .arg(branch)
        .current_dir(cwd)
        .git_read_output()
        .context("failed to validate the branch name")?;
    if !validation.status.success() {
        bail!("{}", command_error(&validation));
    }
    let output = crate::command_env::search_path_command("git")
        .args(["switch", "-c"])
        .arg(branch)
        .current_dir(cwd)
        .git_mutation_output()
        .context("failed to execute git switch")?;
    if !output.status.success() {
        bail!("{}", command_error(&output));
    }
    inspect(cwd)?.ok_or_else(|| anyhow!("the workspace is no longer a Git repository"))
}

/// Re-point a worktree's detached HEAD at `base`, discarding working-tree
/// changes — an unstarted draft re-picking its base branch. Detaching
/// first keeps a worktree that acquired a branch from moving that branch's
/// ref. Nothing is checked out, so branches owned by other worktrees are
/// valid targets. Returns the refreshed snapshot like [`checkout`].
pub fn reset_to_base(cwd: &Path, base: &str) -> anyhow::Result<BranchSnapshot> {
    if !crate::worktree::is_linked_worktree(cwd) {
        bail!("{} is not a linked worktree", cwd.display());
    }
    let detach = crate::command_env::search_path_command("git")
        .args(["switch", "--detach", "HEAD"])
        .current_dir(cwd)
        .git_mutation_output()
        .context("failed to execute git switch")?;
    if !detach.status.success() {
        bail!("{}", command_error(&detach));
    }
    crate::git_commit::git_success(cwd, &["reset", "--quiet", "--hard", base])?;
    inspect(cwd)?.ok_or_else(|| anyhow!("the workspace is no longer a Git repository"))
}

fn git_stdout(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = crate::command_env::search_path_command("git")
        .args(args)
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if !output.status.success() {
        bail!("{}", command_error(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn optional_stdout(cwd: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    let output = crate::command_env::search_path_command("git")
        .args(args)
        .current_dir(cwd)
        .git_read_output()
        .context("failed to execute git")?;
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ));
    }
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    bail!("{}", command_error(&output))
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
mod host_tests {
    use super::*;
    use uuid::Uuid;

    fn run_git(cwd: &Path, args: &[&str]) {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", command_error(&output));
    }

    fn repository() -> PathBuf {
        let root = std::env::temp_dir().join(format!("waku-branch-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        run_git(&root, &["init", "-b", "main"]);
        // Byte-exact file assertions: Windows CI checks out CRLF under the
        // runner's global autocrlf unless the repo pins it off.
        run_git(&root, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("README.md"), "main\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(
            &root,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "initial",
            ],
        );
        run_git(&root, &["branch", "feature"]);
        root
    }

    #[test]
    fn discovers_current_and_worktree_owned_branches() {
        let repository = repository();
        let other = repository.with_extension("other-worktree");
        run_git(
            &repository,
            &["worktree", "add", "-b", "occupied", other.to_str().unwrap()],
        );

        let snapshot = inspect_metadata(&repository).unwrap().unwrap();
        assert_eq!(snapshot.current.as_deref(), Some("main"));
        assert_eq!(snapshot.branches[0].name, "main");
        assert!(
            snapshot
                .branches
                .iter()
                .all(|branch| branch.last_commit_at.is_some())
        );
        assert!(
            snapshot
                .branches
                .iter()
                .find(|branch| branch.name == "occupied")
                .unwrap()
                .checked_out_elsewhere
        );
        assert!(
            !snapshot
                .branches
                .iter()
                .find(|branch| branch.name == "feature")
                .unwrap()
                .checked_out_elsewhere
        );
    }

    #[test]
    fn captures_the_origin_remote_url() {
        let repository = repository();
        assert_eq!(
            inspect_metadata(&repository).unwrap().unwrap().origin_url,
            None
        );
        run_git(
            &repository,
            &["remote", "add", "origin", "git@github.com:owner/repo.git"],
        );
        let snapshot = inspect_metadata(&repository).unwrap().unwrap();
        assert_eq!(
            snapshot.origin_url.as_deref(),
            Some("git@github.com:owner/repo.git")
        );
    }

    #[test]
    fn metadata_handles_non_repositories_unborn_and_detached_heads() {
        let root = std::env::temp_dir().join(format!("waku-branch-metadata-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        assert_eq!(inspect_metadata(&root).unwrap(), None);
        assert_eq!(inspect_identity(&root).unwrap(), None);
        run_git(&root, &["init", "-b", "main"]);
        let unborn = inspect_metadata(&root).unwrap().unwrap();
        assert_eq!(unborn.current.as_deref(), Some("main"));
        assert_eq!(unborn.default_branch.as_deref(), Some("main"));
        assert!(unborn.detached_head.is_none());
        assert!(unborn.branches.is_empty());
        let identity = inspect_identity(&root).unwrap().unwrap();
        assert_eq!(identity.repository, unborn.repository);
        assert_eq!(identity.display_branch(), unborn.display_branch());
        fs::remove_dir_all(&root).unwrap();

        let repository = repository();
        run_git(&repository, &["checkout", "--detach", "HEAD"]);
        let detached = inspect_metadata(&repository).unwrap().unwrap();
        assert!(detached.current.is_none());
        assert_eq!(detached.display_branch(), detached.detached_head.as_deref());
        assert!(detached.detached_head.is_some());
        let identity = inspect_identity(&repository).unwrap().unwrap();
        assert_eq!(identity.display_branch(), detached.display_branch());
        fs::remove_dir_all(repository).unwrap();
    }

    #[test]
    fn focused_inspection_skips_worktree_scans() {
        const CHILD_REPOSITORY: &str = "GODDARD_TEST_BRANCH_INSPECTION_REPOSITORY";
        const CHILD_KIND: &str = "GODDARD_TEST_BRANCH_INSPECTION_KIND";
        if let Some(repository) = std::env::var_os(CHILD_REPOSITORY) {
            let repository = PathBuf::from(repository);
            let kind = std::env::var(CHILD_KIND).unwrap();
            if kind == "identity" {
                let snapshot = inspect_identity(&repository).unwrap().unwrap();
                assert_eq!(snapshot.display_branch(), Some("main"));
                assert!(snapshot.branches.is_empty());
            } else if kind == "metadata" {
                let snapshot = inspect_metadata(&repository).unwrap().unwrap();
                assert_eq!(snapshot.current.as_deref(), Some("main"));
                assert!(
                    snapshot
                        .branches
                        .iter()
                        .any(|branch| branch.name == "feature")
                );
            } else {
                let snapshot = inspect_upstream(&repository).unwrap().unwrap();
                assert_eq!(snapshot.display_branch(), Some("main"));
                let upstream = snapshot.upstream.unwrap();
                assert_eq!(upstream.name, "feature");
                assert_eq!((upstream.ahead, upstream.behind), (0, 0));
            }
            return;
        }

        let repository = repository();
        run_git(
            &repository,
            &["branch", "--set-upstream-to=feature", "main"],
        );
        fs::write(repository.join("README.md"), "main\nmodified\n").unwrap();
        fs::write(repository.join("untracked.txt"), "untracked\n").unwrap();
        for kind in ["identity", "metadata", "upstream"] {
            let trace = repository.join(format!(".git/{kind}-trace.jsonl"));
            // Keep Git's tracing environment inside a child test process so
            // parallel tests do not mutate or observe process-global state.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "git_branch::host_tests::focused_inspection_skips_worktree_scans",
                    "--nocapture",
                ])
                .env(CHILD_REPOSITORY, &repository)
                .env(CHILD_KIND, kind)
                .env("GIT_TRACE2_EVENT", &trace)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let commands = fs::read_to_string(trace)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .filter(|event| event["event"] == "start")
                .filter_map(|event| {
                    event["argv"]
                        .as_array()
                        .and_then(|args| args.get(1))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>();
            assert!(
                !commands.is_empty(),
                "Git trace must observe the inspection"
            );
            assert!(
                !commands
                    .iter()
                    .any(|command| matches!(command.as_str(), "diff" | "ls-files" | "status")),
                "{kind} inspected worktree contents: {commands:?}"
            );
            if kind == "identity" {
                assert_eq!(commands, ["rev-parse", "branch"]);
            } else if kind == "metadata" {
                assert!(!commands.iter().any(|command| command == "rev-list"));
            } else {
                assert!(commands.iter().any(|command| command == "rev-list"));
            }
        }
        fs::remove_dir_all(repository).unwrap();
    }

    #[test]
    fn switches_and_creates_branches() {
        let repository = repository();
        let switched = checkout(&repository, "feature").unwrap();
        assert_eq!(switched.current.as_deref(), Some("feature"));

        let created = create_and_checkout(&repository, "topic/new-picker").unwrap();
        assert_eq!(created.current.as_deref(), Some("topic/new-picker"));
        assert!(
            created
                .branches
                .iter()
                .any(|branch| branch.name == "topic/new-picker")
        );
    }

    /// Put `feature` one commit ahead of `main` so a reset's target is
    /// distinguishable from its starting point.
    fn diverge_feature(repository: &Path) {
        run_git(repository, &["checkout", "feature"]);
        fs::write(repository.join("FEATURE.md"), "feature\n").unwrap();
        run_git(repository, &["add", "FEATURE.md"]);
        run_git(
            repository,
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
        run_git(repository, &["checkout", "main"]);
    }

    #[test]
    fn resets_a_detached_worktree_to_a_new_base() {
        let repository = repository();
        diverge_feature(&repository);
        let worktree = repository.with_extension("draft-worktree");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        fs::write(worktree.join("README.md"), "scratch\n").unwrap();

        let snapshot = reset_to_base(&worktree, "feature").unwrap();
        assert_eq!(snapshot.current, None);
        assert_eq!(
            git_stdout(&worktree, &["rev-parse", "HEAD"]).unwrap(),
            git_stdout(&repository, &["rev-parse", "feature"]).unwrap()
        );
        // The dirty tracked file is discarded, not carried.
        assert_eq!(
            fs::read_to_string(worktree.join("README.md")).unwrap(),
            "main\n"
        );
    }

    #[test]
    fn a_reset_detaches_instead_of_moving_an_attached_branch() {
        let repository = repository();
        diverge_feature(&repository);
        let worktree = repository.with_extension("attached-worktree");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-b",
                "attached",
                worktree.to_str().unwrap(),
                "main",
            ],
        );

        reset_to_base(&worktree, "feature").unwrap();
        assert_eq!(inspect(&worktree).unwrap().unwrap().current, None);
        // `attached` kept its commit — only the worktree's HEAD moved.
        assert_eq!(
            git_stdout(&repository, &["rev-parse", "attached"]).unwrap(),
            git_stdout(&repository, &["rev-parse", "main"]).unwrap()
        );
    }

    /// Simulate a fetched remote: `refs/remotes/origin/<branch>` points at
    /// HEAD, and `local_branch` tracks it when `track` is set. The remote
    /// itself must exist or `@{upstream}` cannot resolve `branch.*.merge`.
    fn fake_origin(repository: &Path, remote_branch: &str, track: Option<&str>) {
        let has_remote = crate::command_env::search_path_command("git")
            .args(["remote", "get-url", "origin"])
            .current_dir(repository)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !has_remote {
            run_git(
                repository,
                &["remote", "add", "origin", "https://github.com/o/r.git"],
            );
        }
        let head = git_stdout(repository, &["rev-parse", "HEAD"]).unwrap();
        run_git(
            repository,
            &[
                "update-ref",
                &format!("refs/remotes/origin/{remote_branch}"),
                &head,
            ],
        );
        if let Some(local) = track {
            run_git(
                repository,
                &["config", &format!("branch.{local}.remote"), "origin"],
            );
            run_git(
                repository,
                &[
                    "config",
                    &format!("branch.{local}.merge"),
                    &format!("refs/heads/{remote_branch}"),
                ],
            );
        }
    }

    fn commit_file(repository: &Path, name: &str, contents: &str, message: &str) {
        fs::write(repository.join(name), contents).unwrap();
        run_git(repository, &["add", name]);
        run_git(
            repository,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                message,
            ],
        );
    }

    #[test]
    fn remote_file_reports_files_on_the_upstream_ref() {
        let repository = repository();
        fake_origin(&repository, "main", Some("main"));

        let hit = remote_file(&repository, "README.md").unwrap().unwrap();
        assert_eq!(hit.reference, "main");
        assert_eq!(hit.path, "README.md");

        // Untracked files can never be on the remote.
        fs::write(repository.join("scratch.txt"), "new\n").unwrap();
        assert_eq!(remote_file(&repository, "scratch.txt").unwrap(), None);

        // Committed locally but not at the remote ref — the remote cannot
        // serve what was never pushed.
        commit_file(&repository, "UNPUSHED.md", "x\n", "unpushed");
        assert_eq!(remote_file(&repository, "UNPUSHED.md").unwrap(), None);
    }

    #[test]
    fn remote_file_uses_the_remote_branch_name_and_fallbacks() {
        let repository = repository();
        // Local branch name differs from the remote branch it tracks.
        run_git(&repository, &["switch", "-c", "renamed"]);
        fake_origin(&repository, "real-name", Some("renamed"));
        let hit = remote_file(&repository, "README.md").unwrap().unwrap();
        assert_eq!(hit.reference, "real-name");

        // No upstream configured, but origin carries a same-named branch.
        run_git(&repository, &["switch", "-c", "loose", "main"]);
        fake_origin(&repository, "loose", None);
        let hit = remote_file(&repository, "README.md").unwrap().unwrap();
        assert_eq!(hit.reference, "loose");
    }

    #[test]
    fn remote_file_detached_head_requires_a_pushed_commit() {
        let repository = repository();
        fake_origin(&repository, "main", None);
        run_git(&repository, &["switch", "--detach", "HEAD"]);
        let sha = git_stdout(&repository, &["rev-parse", "HEAD"]).unwrap();

        let hit = remote_file(&repository, "README.md").unwrap().unwrap();
        assert_eq!(hit.reference, sha);

        // A commit no origin ref contains cannot resolve on the remote.
        commit_file(&repository, "LOCAL.md", "x\n", "local only");
        assert_eq!(remote_file(&repository, "README.md").unwrap(), None);
    }

    #[test]
    fn a_reset_targets_a_branch_another_worktree_owns() {
        let repository = repository();
        let occupied = repository.with_extension("occupied-worktree");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-b",
                "occupied",
                occupied.to_str().unwrap(),
            ],
        );
        let draft = repository.with_extension("draft-worktree");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "--detach",
                draft.to_str().unwrap(),
                "main",
            ],
        );

        // `git switch` would refuse the owned branch; the reset detaches at
        // its commit instead.
        let snapshot = reset_to_base(&draft, "occupied").unwrap();
        assert_eq!(snapshot.current, None);
        assert_eq!(
            git_stdout(&draft, &["rev-parse", "HEAD"]).unwrap(),
            git_stdout(&repository, &["rev-parse", "occupied"]).unwrap()
        );
    }

    #[test]
    fn reports_divergence_from_the_configured_upstream() {
        let repository = repository();
        assert_eq!(inspect(&repository).unwrap().unwrap().upstream, None);

        // A same-directory "remote" keeps the fixture offline; the clone's
        // main tracks origin/main through the ordinary clone setup.
        let remote = repository.with_extension("remote");
        run_git(
            &repository,
            &["clone", "--bare", ".", remote.to_str().unwrap()],
        );
        let checkout = repository.with_extension("checkout");
        run_git(
            &repository,
            &[
                "clone",
                remote.to_str().unwrap(),
                checkout.to_str().unwrap(),
            ],
        );

        let snapshot = inspect(&checkout).unwrap().unwrap();
        let upstream = snapshot.upstream.unwrap();
        assert_eq!(upstream.name, "origin/main");
        assert_eq!((upstream.ahead, upstream.behind), (0, 0));

        // One commit on each side diverges the tracking ref from HEAD. The
        // bare remote has no work tree, so the upstream commit is made in the
        // original repository and pushed.
        fs::write(repository.join("UPSTREAM.md"), "upstream\n").unwrap();
        run_git(&repository, &["add", "UPSTREAM.md"]);
        run_git(
            &repository,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "upstream",
            ],
        );
        run_git(&repository, &["push", remote.to_str().unwrap(), "main"]);
        run_git(&checkout, &["fetch", "origin"]);
        fs::write(checkout.join("LOCAL.md"), "local\n").unwrap();
        run_git(&checkout, &["add", "LOCAL.md"]);
        run_git(
            &checkout,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "-m",
                "local",
            ],
        );

        let upstream = inspect(&checkout).unwrap().unwrap().upstream.unwrap();
        assert_eq!((upstream.ahead, upstream.behind), (1, 1));
    }

    #[test]
    fn counts_tracked_worktree_changes() {
        let repository = repository();
        fs::write(repository.join("README.md"), "main\nsecond\n").unwrap();

        let snapshot = inspect(&repository).unwrap().unwrap();
        assert_eq!((snapshot.additions, snapshot.deletions), (1, 0));
    }

    #[test]
    fn counts_tracked_and_untracked_changes_in_a_linked_worktree() {
        let repository = repository();
        let worktree = repository.with_extension("linked-worktree");
        run_git(
            &repository,
            &[
                "worktree",
                "add",
                "-b",
                "linked-worktree",
                worktree.to_str().unwrap(),
            ],
        );
        fs::write(worktree.join("README.md"), "main\nsecond\n").unwrap();
        fs::write(worktree.join("new file.txt"), "first\nsecond").unwrap();
        fs::write(worktree.join("binary.dat"), b"binary\0content\n").unwrap();

        let snapshot = inspect(&worktree).unwrap().unwrap();
        assert_eq!((snapshot.additions, snapshot.deletions), (3, 0));
    }
}
