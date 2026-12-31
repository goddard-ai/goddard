//! Daemon-owned Git checkpoint capture and restoration.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use waku_protocol::model::{Checkpoint, CheckpointFile, CheckpointStatus, unix_time};

const TURN_START_METADATA_PREFIX: &str = "Waku-Turn-Start: ";
pub(crate) const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// The side index every snapshot on a worktree shares, kept in the worktree's
/// own git dir so its stat cache stays valid for that checkout. Reuse is what
/// makes `git add` incremental: entries whose stat is unchanged skip hashing,
/// so the per-capture cost tracks changed files instead of worktree size.
const CHECKPOINT_INDEX_NAME: &str = "waku-checkpoint-index";
const CHECKPOINT_INDEX_STATE_NAME: &str = "waku-checkpoint-index.json";
const TURN_CAPTURE_TIMEOUT: Duration = Duration::from_secs(30);
/// Ref tips pinned as parents of a turn-start snapshot. Past this bound the
/// commit object would grow with the repository's ref count on every turn.
const MAX_TURN_START_PARENTS: usize = 512;

#[derive(Debug, Deserialize, Serialize)]
struct TurnStartMetadata {
    head: Option<String>,
    branch: Option<String>,
    refs: BTreeMap<String, String>,
}

/// The private index is reusable only while it still describes the same
/// worktree base. Its tree keeps captured uncommitted files warm between turns.
#[derive(Debug, Default, Deserialize, Serialize)]
struct CheckpointIndexState {
    head: Option<String>,
    tree: String,
    #[serde(default)]
    untracked_paths: Vec<Vec<u8>>,
}

thread_local! {
    static TURN_CAPTURE_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    static TURN_CAPTURE_CANCELLATION: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

struct CaptureCancellationScope(Option<Arc<AtomicBool>>);

impl Drop for CaptureCancellationScope {
    fn drop(&mut self) {
        TURN_CAPTURE_CANCELLATION.with(|current| *current.borrow_mut() = self.0.take());
    }
}

/// Interrupt background capture before a user action mutates shared turn refs.
pub fn with_capture_cancellation<T>(
    cancellation: Arc<AtomicBool>,
    capture: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let previous = TURN_CAPTURE_CANCELLATION.with(|current| current.replace(Some(cancellation)));
    let _scope = CaptureCancellationScope(previous);
    with_turn_capture_deadline(|| {
        remaining_capture_time()?;
        let result = capture();
        remaining_capture_time()?;
        result
    })
}

#[derive(Debug)]
struct TurnCaptureDeadlineExceeded;

impl Display for TurnCaptureDeadlineExceeded {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("turn checkpoint capture exceeded its 30-second time limit")
    }
}

impl std::error::Error for TurnCaptureDeadlineExceeded {}

struct TurnCaptureDeadlineScope {
    previous: Option<Instant>,
}

impl Drop for TurnCaptureDeadlineScope {
    fn drop(&mut self) {
        TURN_CAPTURE_DEADLINE.with(|deadline| deadline.set(self.previous));
    }
}

pub fn with_turn_capture_deadline<T>(
    capture: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    with_capture_deadline(TURN_CAPTURE_TIMEOUT, capture)
}

/// An absolute cutoff that can follow a capture across an admission wait.
pub fn turn_capture_deadline() -> Instant {
    TURN_CAPTURE_DEADLINE
        .with(Cell::get)
        .unwrap_or_else(|| Instant::now() + TURN_CAPTURE_TIMEOUT)
}

pub fn with_turn_capture_deadline_at<T>(
    deadline: Instant,
    capture: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    with_capture_cutoff(deadline, capture)
}

fn with_capture_deadline<T>(
    timeout: Duration,
    capture: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let deadline = TURN_CAPTURE_DEADLINE
        .with(Cell::get)
        .unwrap_or_else(|| Instant::now() + timeout);
    with_capture_cutoff(deadline, capture)
}

fn with_capture_cutoff<T>(
    deadline: Instant,
    capture: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let previous = TURN_CAPTURE_DEADLINE.with(Cell::get);
    let deadline = previous.map_or(deadline, |previous| previous.min(deadline));
    TURN_CAPTURE_DEADLINE.with(|current| current.set(Some(deadline)));
    let _scope = TurnCaptureDeadlineScope { previous };
    let result = capture();
    if Instant::now() >= deadline {
        return Err(TurnCaptureDeadlineExceeded.into());
    }
    result
}

pub fn remaining_capture_time() -> anyhow::Result<Option<Duration>> {
    if TURN_CAPTURE_CANCELLATION.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
    }) {
        anyhow::bail!("turn checkpoint capture superseded by a workspace change");
    }
    TURN_CAPTURE_DEADLINE.with(|deadline| {
        let Some(deadline) = deadline.get() else {
            return Ok(None);
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(TurnCaptureDeadlineExceeded.into())
        } else {
            Ok(Some(remaining))
        }
    })
}

pub fn lock_capture_mutex<'a, T: ?Sized>(
    lock: &'a Mutex<T>,
) -> anyhow::Result<parking_lot::MutexGuard<'a, T>> {
    loop {
        match remaining_capture_time()? {
            Some(timeout) => {
                if let Some(guard) = lock.try_lock_for(timeout.min(Duration::from_millis(10))) {
                    remaining_capture_time()?;
                    return Ok(guard);
                }
            }
            None => return Ok(lock.lock()),
        }
    }
}

pub fn checkpoint_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-{turn_count}")
}

pub fn turn_start_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-start-{turn_count}")
}

pub fn turn_diff_base_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-diff-{turn_count}")
}

/// The commit `HEAD` named when the turn started — a cheap marker written
/// before the full start snapshot so a failed or abandoned capture still
/// leaves a diff base. It carries no worktree state, so diffing against it
/// charges files that were already dirty to the turn.
pub fn turn_base_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-base-{turn_count}")
}

/// Snapshot of the whole worktree taken when a session is archived, so the
/// worktree can be removed without losing work. Living under the shared
/// `refs/waku/session-<id>-` prefix means session ref deletion — including
/// the archived-session retention purge — collects it with the rest.
pub fn archive_ref(session_id: Uuid) -> String {
    format!("refs/waku/session-{session_id}-archive")
}

/// Capture the exact workspace state accepted for a turn before its provider
/// starts. This is intentionally distinct from the preceding turn's ending
/// checkpoint: a branch switch or terminal edit between turns must not be
/// attributed to either response.
pub fn capture_turn_start(cwd: &Path, session_id: Uuid, turn_count: usize) -> anyhow::Result<()> {
    with_turn_capture_deadline(|| capture_turn_start_inner(cwd, session_id, turn_count))
}

fn capture_turn_start_inner(cwd: &Path, session_id: Uuid, turn_count: usize) -> anyhow::Result<()> {
    if !is_git_repository(cwd) {
        return Ok(());
    }

    let head = resolve_ref(cwd, "HEAD");
    let branch = symbolic_head(cwd);
    // The base marker costs one ref update and lands before the expensive
    // snapshot: a client timeout or mid-capture failure then still leaves the
    // ending diff a usable base.
    if let Some(head) = head.as_ref() {
        update_refs(
            cwd,
            format!("update {} {head}\n", turn_base_ref(session_id, turn_count)),
        )?;
    }
    let refs = repository_refs(cwd)?;
    let metadata = TurnStartMetadata {
        head: head.clone(),
        branch,
        refs,
    };
    let message = format!(
        "Goddard turn start snapshot\n\n{TURN_START_METADATA_PREFIX}{}",
        serde_json::to_string(&metadata)?
    );
    // HEAD is always a parent — a recreated worktree comes up on the real
    // commit — and ref tips ride along so a force-push or prune cannot drop a
    // commit a later diff base still names. The list is capped: attribution
    // no longer depends on it (`rev-list` names its exclusions directly), so
    // a capped tip only loses the reachability pin.
    let mut parents = Vec::new();
    let mut seen = HashSet::new();
    if let Some(head) = head.as_ref()
        && seen.insert(head.clone())
    {
        parents.push(head.clone());
    }
    for commit in metadata.refs.values() {
        if seen.insert(commit.clone()) {
            if parents.len() >= MAX_TURN_START_PARENTS {
                break;
            }
            parents.push(commit.clone());
        }
    }
    let commit = capture_worktree_commit_from(cwd, head.as_deref(), &message, &parents)?;
    let start_ref = turn_start_ref(session_id, turn_count);
    let baseline_ref = checkpoint_ref(session_id, turn_count.saturating_sub(1));
    let mut commands = format!("update {start_ref} {commit}\n");
    if !has_ref(cwd, &baseline_ref) {
        commands.push_str(&format!("update {baseline_ref} {commit}\n"));
    }
    update_refs(cwd, commands)?;
    Ok(())
}

pub fn capture_turn(cwd: &Path, session_id: Uuid, turn_count: usize) -> anyhow::Result<Checkpoint> {
    with_turn_capture_deadline(|| capture_turn_inner(cwd, session_id, turn_count))
}

fn capture_turn_inner(
    cwd: &Path,
    session_id: Uuid,
    turn_count: usize,
) -> anyhow::Result<Checkpoint> {
    let git_ref = checkpoint_ref(session_id, turn_count);
    if !is_git_repository(cwd) {
        return Ok(Checkpoint {
            turn_count,
            git_ref,
            status: CheckpointStatus::Unavailable,
            files: Vec::new(),
            additions: 0,
            deletions: 0,
            created_at: unix_time(),
        });
    }

    let end_branch = symbolic_head(cwd);
    let end_head = resolve_ref(cwd, "HEAD");
    let start_ref = turn_start_ref(session_id, turn_count);
    let has_start_ref = turn_count > 0 && has_ref(cwd, &start_ref);
    let end_commit = if has_start_ref {
        capture_worktree_commit_from_turn_start(cwd, &start_ref, end_head.as_deref())?
    } else {
        capture_worktree_commit_from(cwd, end_head.as_deref(), "Goddard worktree snapshot", &[])?
    };
    let files = if turn_count == 0 {
        Vec::new()
    } else {
        let legacy_ref = checkpoint_ref(session_id, turn_count - 1);
        let diff_base = if has_start_ref {
            prepare_turn_diff_base(
                cwd,
                session_id,
                turn_count,
                &start_ref,
                end_head.as_deref(),
                end_branch.as_deref(),
            )?
        } else if has_ref(cwd, &legacy_ref) {
            legacy_ref
        } else {
            // The start snapshot never landed — the pre-turn HEAD marker is
            // the closest remaining base.
            turn_base_ref(session_id, turn_count)
        };
        if has_ref(cwd, &diff_base) {
            diff_files(cwd, &diff_base, &end_commit)?
        } else {
            Vec::new()
        }
    };
    // Publish the ending ref only after diff calculation succeeds. If Git
    // hits the capture deadline here, the next attempt must not dedupe from
    // a snapshot whose file list was never produced.
    git_output(cwd, ["update-ref", &git_ref, &end_commit])?;
    let additions = files.iter().map(|file| file.additions).sum();
    let deletions = files.iter().map(|file| file.deletions).sum();
    Ok(Checkpoint {
        turn_count,
        git_ref,
        status: CheckpointStatus::Ready,
        files,
        additions,
        deletions,
        created_at: unix_time(),
    })
}

/// An interrupted turn that never ran a tool can use its starting snapshot.
/// Preserve the existing dirty worktree in that snapshot without scanning it
/// a second time. A moved HEAD or branch needs the normal branch-aware capture.
pub fn capture_untouched_turn(
    cwd: &Path,
    session_id: Uuid,
    turn_count: usize,
) -> anyhow::Result<Option<Checkpoint>> {
    with_turn_capture_deadline(|| capture_untouched_turn_inner(cwd, session_id, turn_count))
}

fn capture_untouched_turn_inner(
    cwd: &Path,
    session_id: Uuid,
    turn_count: usize,
) -> anyhow::Result<Option<Checkpoint>> {
    let start_ref = turn_start_ref(session_id, turn_count);
    if !has_ref(cwd, &start_ref) {
        return Ok(None);
    }
    let metadata = turn_start_metadata(cwd, &start_ref)?;
    if metadata.head != resolve_ref(cwd, "HEAD") || metadata.branch != symbolic_head(cwd) {
        return Ok(None);
    }
    let git_ref = checkpoint_ref(session_id, turn_count);
    let start_commit = resolve_ref(cwd, &start_ref)
        .ok_or_else(|| anyhow!("turn starting checkpoint `{start_ref}` is unavailable"))?;
    git_output(cwd, ["update-ref", &git_ref, &start_commit])?;
    Ok(Some(Checkpoint {
        turn_count,
        git_ref,
        status: CheckpointStatus::Ready,
        files: Vec::new(),
        additions: 0,
        deletions: 0,
        created_at: unix_time(),
    }))
}

/// Snapshot the whole worktree — including untracked files — into `git_ref`.
/// The commit's first parent is the checkout's HEAD, so a worktree recreated
/// from the ref can come up on the real commit with the snapshot's
/// difference replayed as uncommitted work rather than as a detached root
/// commit with no history.
pub fn capture_ref(cwd: &Path, git_ref: &str) -> anyhow::Result<()> {
    if !is_git_repository(cwd) {
        bail!("checkpoints require a Git repository");
    }

    let head = resolve_ref(cwd, "HEAD");
    let parents = head.iter().cloned().collect::<Vec<_>>();
    let commit =
        capture_worktree_commit_from(cwd, head.as_deref(), "Goddard worktree snapshot", &parents)?;
    git_output(cwd, ["update-ref", git_ref, &commit])?;
    Ok(())
}

/// Save a clean archive snapshot without changing the checkout or its index.
/// The first parent remains HEAD so restoring the archive preserves history.
/// Callers may remove the checkout only after verifying this ref exists.
pub fn capture_committed_ref(cwd: &Path, git_ref: &str) -> anyhow::Result<()> {
    let head =
        resolve_ref(cwd, "HEAD").ok_or_else(|| anyhow!("a committed archive requires HEAD"))?;
    let tree = git_output(cwd, ["rev-parse", &format!("{head}^{{tree}}")])?;
    let commit = commit_tree(cwd, tree.trim(), "Goddard clean archive", &[head])?;
    git_output(cwd, ["update-ref", git_ref, &commit])?;
    Ok(())
}

/// Capture the current worktree and untracked files as a dangling commit.
///
/// This shares the checkpoint path's isolated per-worktree index, so it
/// never stages or unstages the user's files. Review uses the returned
/// treeish to compare a stable worktree snapshot while edits continue on
/// disk.
pub fn capture_worktree_commit(cwd: &Path) -> anyhow::Result<String> {
    if !is_git_repository(cwd) {
        bail!("worktree snapshots require a Git repository");
    }

    let head = resolve_ref(cwd, "HEAD");
    capture_worktree_commit_from(cwd, head.as_deref(), "Goddard worktree snapshot", &[])
}

fn capture_worktree_commit_from(
    cwd: &Path,
    head: Option<&str>,
    message: &str,
    parents: &[String],
) -> anyhow::Result<String> {
    capture_worktree_commit_with_base(cwd, head, message, parents, None)
}

fn capture_worktree_commit_from_turn_start(
    cwd: &Path,
    start_ref: &str,
    head: Option<&str>,
) -> anyhow::Result<String> {
    // Pin the real ending HEAD. The snapshot tree can also contain dirty
    // files, so neither its object ID nor its tree identifies a user commit.
    let parents = head.into_iter().map(str::to_owned).collect::<Vec<_>>();
    capture_worktree_commit_with_base(
        cwd,
        head,
        "Goddard worktree snapshot",
        &parents,
        Some(start_ref),
    )
}

/// Whether a commit introduced during this turn is still reachable from the
/// checkout and missing from the branch the Land action would update.
pub fn turn_has_unlanded_commits(
    cwd: &Path,
    session_id: Uuid,
    turn_count: usize,
    recorded_base: Option<&str>,
) -> anyhow::Result<bool> {
    let start_ref = turn_start_ref(session_id, turn_count);
    let Some(start_snapshot) = resolve_ref(cwd, &start_ref) else {
        return Ok(false);
    };
    let Some(end_snapshot) = resolve_ref(cwd, &checkpoint_ref(session_id, turn_count)) else {
        return Ok(false);
    };
    // An untouched turn reuses the start snapshot. Older ending snapshots
    // have no parent and provide no evidence of the real ending HEAD.
    if start_snapshot == end_snapshot {
        return Ok(false);
    }
    let Some(end_head) = resolve_ref(cwd, &format!("{end_snapshot}^1")) else {
        return Ok(false);
    };
    let start = turn_start_metadata(cwd, &start_snapshot)?;
    if start.head.as_deref() == Some(&end_head) {
        return Ok(false);
    }
    let Some(base) = crate::git_panel::land_base(cwd, recorded_base)? else {
        return Ok(false);
    };
    let Some(current_head) = resolve_ref(cwd, "HEAD") else {
        return Ok(false);
    };
    // Common ancestors restrict the walk to commits that were present at
    // settle and are still reachable now, even after a later ref change.
    let common = if current_head == end_head {
        end_head
    } else {
        git_output(cwd, ["merge-base", "--all", &end_head, &current_head])?
    };
    let input = format!(
        "{}\n--not\nrefs/heads/{base}\n{}",
        common.trim(),
        turn_start_exclusions(&start_snapshot, &start),
    );
    let commits = git_stdin(
        cwd,
        ["rev-list", "--max-count=1", "--stdin"],
        input.as_bytes(),
    )?;
    Ok(!commits.trim().is_empty())
}

fn capture_worktree_commit_with_base(
    cwd: &Path,
    head: Option<&str>,
    message: &str,
    parents: &[String],
    start_ref: Option<&str>,
) -> anyhow::Result<String> {
    with_turn_capture_deadline(|| {
        capture_worktree_commit_with_base_inner(cwd, head, message, parents, start_ref)
    })
}

fn capture_worktree_commit_with_base_inner(
    cwd: &Path,
    head: Option<&str>,
    message: &str,
    parents: &[String],
    start_ref: Option<&str>,
) -> anyhow::Result<String> {
    if !is_git_repository(cwd) {
        bail!("worktree snapshots require a Git repository");
    }

    let git_dir = worktree_git_dir(cwd)?;
    let index = git_dir.join(CHECKPOINT_INDEX_NAME);
    // `status -z` and `diff-files` report repository-relative paths while
    // `git add` resolves pathspecs against its working directory, so the
    // capture plumbing runs at the worktree root — the one place both
    // conventions agree. `scope` keeps the capture inside the caller's
    // subtree when it sits below the root.
    let (root, scope) = worktree_root_and_scope(cwd)?;
    // Every snapshot writes through the same side index, so two captures on
    // one worktree must not overlap. Captures on different worktrees keep
    // their own indexes and stay independent.
    let capture_lock = capture_lock(&git_dir);
    let _capture = lock_capture_mutex(&capture_lock)?;
    // A capture killed mid-write leaves its index lock behind; the mutex
    // above makes any leftover dead.
    let _ = fs::remove_file(index.with_extension("lock"));

    let state_path = git_dir.join(CHECKPOINT_INDEX_STATE_NAME);
    let mut index_state = fs::read(&state_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<CheckpointIndexState>(&bytes).ok())
        .unwrap_or_default();
    let result = match capture_with_index(
        &root,
        &scope,
        &index,
        head,
        message,
        parents,
        start_ref,
        &mut index_state,
    ) {
        Err(error) if recoverable_index_error(&error) => {
            // A stale or corrupt side index fails plumbing the caller cannot
            // fix. Ignore-rule changes can also make a formerly included
            // untracked path invalid; rebuilding from HEAD re-applies Git's
            // current excludes without forcing ignored content in.
            let _ = fs::remove_file(&index);
            let _ = fs::remove_file(index.with_extension("lock"));
            let _ = fs::remove_file(&state_path);
            index_state = CheckpointIndexState::default();
            capture_with_index(
                &root,
                &scope,
                &index,
                head,
                message,
                parents,
                start_ref,
                &mut index_state,
            )
        }
        ok => ok,
    };
    if result.as_ref().is_err_and(|error| {
        error
            .downcast_ref::<TurnCaptureDeadlineExceeded>()
            .is_some()
    }) {
        // Git killed by the deadline can leave only this private index's lock
        // behind. We hold the per-worktree capture mutex, so it is safe to
        // remove without touching Git's shared repository locks.
        let _ = fs::remove_file(index.with_extension("lock"));
    }
    if result.is_ok() {
        index_state.head = head.map(str::to_owned);
        let save_state = (|| -> anyhow::Result<()> {
            index_state.tree = git_with_index(&root, &index, ["write-tree"])?
                .trim()
                .to_owned();
            if index_state.tree.is_empty() {
                bail!("git write-tree returned no object id for the checkpoint index");
            }
            let bytes = serde_json::to_vec(&index_state)?;
            let temporary = state_path.with_extension("json.tmp");
            fs::write(&temporary, bytes)?;
            fs::rename(temporary, &state_path)?;
            Ok(())
        })();
        if let Err(error) = save_state {
            // The sidecar only avoids future hashing; it is not part of the
            // checkpoint contract. Do not turn an already-created snapshot
            // into a capture failure because the cache could not be saved.
            eprintln!("checkpoint index cache save failed: {error:#}");
            let _ = fs::remove_file(&state_path);
        }
    }
    result
}

fn capture_with_index(
    root: &Path,
    scope: &str,
    index: &Path,
    head: Option<&str>,
    message: &str,
    parents: &[String],
    start_ref: Option<&str>,
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<String> {
    if let Some(start_ref) = start_ref {
        if index.exists() && index_state.head.as_deref() == head && !index_state.tree.is_empty() {
            let start_tree = git_output(root, ["rev-parse", &format!("{start_ref}^{{tree}}")])?;
            if index_state.tree == start_tree.trim() {
                return capture_with_cached_turn_end_index(
                    root,
                    scope,
                    index,
                    start_ref,
                    message,
                    parents,
                    index_state,
                );
            }
        }
        index_state.tree.clear();
        return capture_with_turn_start_index(
            root,
            scope,
            index,
            start_ref,
            message,
            parents,
            index_state,
        );
    }

    if head.is_some()
        && index.exists()
        && index_state.head.as_deref() == head
        && !index_state.tree.is_empty()
    {
        return capture_with_cached_index(root, scope, index, head, message, parents, index_state);
    }

    // A clean worktree commits HEAD's tree outright — no index writes and no
    // hashing at all. Status runs against the side index, which keeps it off
    // the user's index while still giving it a warm stat cache.
    let changed_paths = worktree_status(root, index, scope)?;
    if let Some(_head) = head
        && changed_paths.is_empty()
        && index.exists()
    {
        let tree = git_with_index(root, index, ["write-tree"])?
            .trim()
            .to_owned();
        if tree.is_empty() {
            bail!("git rev-parse returned no tree id");
        }
        return commit_tree(root, &tree, message, parents);
    }
    if let Some(head) = head {
        git_with_index(root, index, ["read-tree", head])?;
        // The status above ran against the previous capture's index, so a HEAD
        // move since then — a merge, rebase, or checkout that deletes a file —
        // leaves it naming paths the reseeded index no longer contains and the
        // worktree lacks. Rescan against the fresh index so `git add` never
        // receives a pathspec it cannot match.
        index_state.untracked_paths.clear();
        return capture_with_cached_index(
            root,
            scope,
            index,
            Some(head),
            message,
            parents,
            index_state,
        );
    }
    index_state.untracked_paths = list_untracked_paths(root, index, scope)?;
    git_with_index(root, index, ["add", "-A", "--", scope])?;
    let tree = git_with_index(root, index, ["write-tree"])?
        .trim()
        .to_owned();
    if tree.is_empty() {
        bail!("git write-tree returned no object id");
    }
    commit_tree(root, &tree, message, parents)
}

fn capture_with_turn_start_index(
    root: &Path,
    scope: &str,
    index: &Path,
    start_ref: &str,
    message: &str,
    parents: &[String],
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<String> {
    git_with_index(root, index, ["read-tree", start_ref])?;
    let removed_ignored = remove_now_ignored_untracked(root, index, index_state)?;
    let mut tracked_pathspecs = Vec::new();
    let mut untracked_pathspecs = Vec::new();
    for args in [
        &[
            "diff-files",
            "--name-only",
            "-z",
            "--ignore-submodules=none",
            "--",
            scope,
        ][..],
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            scope,
        ][..],
    ] {
        let paths = git_with_index_output(root, index, args)?.stdout;
        let is_untracked = args[1] == "--others";
        for path in paths
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            if is_untracked {
                index_state.untracked_paths.push(path.to_vec());
                push_literal_pathspec(&mut untracked_pathspecs, path);
            } else {
                push_literal_pathspec(&mut tracked_pathspecs, path);
            }
        }
    }

    if tracked_pathspecs.is_empty() && untracked_pathspecs.is_empty() && !removed_ignored {
        return resolve_ref(root, start_ref)
            .ok_or_else(|| anyhow!("turn starting checkpoint `{start_ref}` is unavailable"));
    }

    stage_changed_paths(root, index, &tracked_pathspecs, &untracked_pathspecs)?;
    let tree = git_with_index(root, index, ["write-tree"])?
        .trim()
        .to_owned();
    if tree.is_empty() {
        bail!("git write-tree returned no object id");
    }
    commit_tree(root, &tree, message, parents)
}

fn capture_with_cached_index(
    root: &Path,
    scope: &str,
    index: &Path,
    _head: Option<&str>,
    message: &str,
    parents: &[String],
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<String> {
    let _ = remove_now_ignored_untracked(root, index, index_state)?;
    let (tracked, untracked) = worktree_delta_paths(root, index, scope, index_state)?;
    let mut tracked_pathspecs = Vec::new();
    for path in &tracked {
        push_literal_pathspec(&mut tracked_pathspecs, path);
    }
    let mut untracked_pathspecs = Vec::new();
    for path in &untracked {
        push_literal_pathspec(&mut untracked_pathspecs, path);
    }
    stage_changed_paths(root, index, &tracked_pathspecs, &untracked_pathspecs)?;
    let tree = git_with_index(root, index, ["write-tree"])?
        .trim()
        .to_owned();
    if tree.is_empty() {
        bail!("git write-tree returned no object id");
    }
    commit_tree(root, &tree, message, parents)
}

fn capture_with_cached_turn_end_index(
    root: &Path,
    scope: &str,
    index: &Path,
    _start_ref: &str,
    message: &str,
    parents: &[String],
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<String> {
    capture_with_cached_index(root, scope, index, None, message, parents, index_state)
}

/// Paths changed relative to the cached snapshot as `(tracked, untracked)` —
/// modifications and deletions in the first list, new non-ignored files in the
/// second. The private index already contains every unchanged file.
fn worktree_delta_paths(
    root: &Path,
    index: &Path,
    scope: &str,
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<(Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    let tracked = git_with_index_output(
        root,
        index,
        [
            "diff-files",
            "--name-only",
            "-z",
            "--ignore-submodules=none",
            "--",
            scope,
        ],
    )?
    .stdout;
    let untracked = list_untracked_paths(root, index, scope)?;
    let mut tracked = tracked
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect::<Vec<_>>();
    for path in &untracked {
        index_state.untracked_paths.push(path.clone());
    }
    tracked.sort();
    tracked.dedup();
    index_state.untracked_paths.sort();
    index_state.untracked_paths.dedup();
    Ok((tracked, untracked))
}

/// Stage the collected worktree paths through the side index.
///
/// `git add` rejects an explicit pathspec beneath an ignored directory even
/// when the file is tracked — the ignore check ignores the index — so tracked
/// paths go through `add -u`, whose update path never consults ignore rules.
/// Untracked paths arrive via `ls-files --exclude-standard` and are
/// non-ignored by construction. `-f` must not be used instead: it would also
/// force ignored contents in under a directory pathspec.
fn stage_changed_paths(
    root: &Path,
    index: &Path,
    tracked: &[u8],
    untracked: &[u8],
) -> anyhow::Result<()> {
    if !tracked.is_empty() {
        git_with_index_input(
            root,
            index,
            ["add", "-u", "--pathspec-from-file=-", "--pathspec-file-nul"],
            tracked,
        )?;
    }
    if !untracked.is_empty() {
        git_with_index_input(
            root,
            index,
            ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
            untracked,
        )?;
    }
    Ok(())
}

fn list_untracked_paths(root: &Path, index: &Path, scope: &str) -> anyhow::Result<Vec<Vec<u8>>> {
    let output = git_with_index_output(
        root,
        index,
        [
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            scope,
        ],
    )?
    .stdout;
    Ok(output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

fn remove_now_ignored_untracked(
    root: &Path,
    index: &Path,
    index_state: &mut CheckpointIndexState,
) -> anyhow::Result<bool> {
    index_state
        .untracked_paths
        .retain(|path| repo_path_from_bytes(root, path).is_some_and(|path| path.exists()));
    if index_state.untracked_paths.is_empty() {
        return Ok(false);
    }
    let mut input = Vec::new();
    for path in &index_state.untracked_paths {
        input.extend_from_slice(path);
        input.push(0);
    }
    let output = git_with_index_input_output(
        root,
        index,
        ["check-ignore", "--no-index", "-z", "--stdin"],
        &input,
    )?;
    if !output.status.success() && output.status.code() != Some(1) {
        bail!("{}", command_error(&output));
    }
    let ignored = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect::<Vec<_>>();
    if ignored.is_empty() {
        return Ok(false);
    }
    let mut pathspecs = Vec::new();
    for path in &ignored {
        push_literal_pathspec(&mut pathspecs, path);
    }
    git_with_index_input(
        root,
        index,
        [
            "rm",
            "--cached",
            "--ignore-unmatch",
            "-r",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &pathspecs,
    )?;
    index_state
        .untracked_paths
        .retain(|path| !ignored.iter().any(|ignored| ignored == path));
    Ok(true)
}

fn repo_path_from_bytes(root: &Path, path: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Some(root.join(OsStr::from_bytes(path)))
    }
    #[cfg(not(unix))]
    {
        Some(root.join(std::str::from_utf8(path).ok()?))
    }
}

fn recoverable_index_error(error: &anyhow::Error) -> bool {
    let error = format!("{error:#}").to_ascii_lowercase();
    [
        "index file corrupt",
        "index file smaller than expected",
        "index file has an unsupported version",
        "paths are ignored by one of your .gitignore files",
        // A path deleted between the delta scan and `git add` — an agent or
        // user editing mid-capture — fails the whole add the same way.
        "did not match any files",
    ]
    .iter()
    .any(|needle| error.contains(needle))
}

/// The worktree root plus the caller's path within it as a pathspec. Both
/// come from `rev-parse`, which answers them relative to `cwd` regardless of
/// how deep inside the checkout the session's working directory sits.
fn worktree_root_and_scope(cwd: &Path) -> anyhow::Result<(PathBuf, String)> {
    let root = git_output(cwd, ["rev-parse", "--show-toplevel"])?
        .trim()
        .to_owned();
    if root.is_empty() {
        bail!("git rev-parse returned no worktree root");
    }
    let prefix = git_output(cwd, ["rev-parse", "--show-prefix"])?;
    let prefix = prefix.trim();
    Ok((
        PathBuf::from(root),
        if prefix.is_empty() {
            ".".to_owned()
        } else {
            prefix.to_owned()
        },
    ))
}

/// Changes relative to the side index, including staged, unstaged, and
/// non-ignored untracked paths. `-z` preserves arbitrary path bytes for the
/// pathspec file. `--untracked-files=normal` reports a fully untracked
/// directory once instead of enumerating it; `git add` expands the directory
/// pathspec, so the snapshot still stores every file while the walk and the
/// record list stay proportional to what actually changed names.
fn worktree_status(root: &Path, index: &Path, scope: &str) -> anyhow::Result<Vec<u8>> {
    Ok(git_with_index_output(
        root,
        index,
        [
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--",
            scope,
        ],
    )?
    .stdout)
}

fn push_literal_pathspec(pathspecs: &mut Vec<u8>, path: &[u8]) {
    pathspecs.extend_from_slice(b":(literal)");
    // Collapsed-directory records end in `/`; a literal pathspec matches the
    // directory itself only without the slash.
    pathspecs.extend_from_slice(path.strip_suffix(b"/").unwrap_or(path));
    pathspecs.push(0);
}

/// The worktree's own admin dir — `.git` on a normal checkout, the
/// per-worktree dir under the common `.git` on a linked one — where the side
/// index lives.
fn worktree_git_dir(cwd: &Path) -> anyhow::Result<PathBuf> {
    let dir = git_output(cwd, ["rev-parse", "--git-dir"])?
        .trim()
        .to_owned();
    if dir.is_empty() {
        bail!("git did not return its directory");
    }
    let dir = PathBuf::from(dir);
    Ok(if dir.is_absolute() {
        dir
    } else {
        cwd.join(dir)
    })
}

/// One lock per worktree git dir, so snapshots sharing a side index can never
/// interleave their index writes.
fn capture_lock(git_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    // Symlinked spellings of one git dir must share a lock.
    let key = git_dir
        .canonicalize()
        .unwrap_or_else(|_| git_dir.to_path_buf());
    LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn prepare_turn_diff_base(
    cwd: &Path,
    session_id: Uuid,
    turn_count: usize,
    start_ref: &str,
    end_head: Option<&str>,
    end_branch: Option<&str>,
) -> anyhow::Result<String> {
    let metadata = turn_start_metadata(cwd, start_ref)?;
    let same_line = match (metadata.branch.as_deref(), end_branch) {
        (Some(start), Some(end)) => start == end,
        (None, None) => metadata.head.as_deref() == end_head,
        _ => false,
    };

    let commit = if same_line {
        resolve_ref(cwd, start_ref)
            .ok_or_else(|| anyhow!("turn starting checkpoint `{start_ref}` is unavailable"))?
    } else {
        let target_base = target_branch_start(cwd, start_ref, &metadata, end_head, end_branch)?;
        virtual_branch_start(cwd, start_ref, metadata.head.as_deref(), &target_base)?
    };
    let diff_ref = turn_diff_base_ref(session_id, turn_count);
    git_output(cwd, ["update-ref", &diff_ref, &commit])?;
    Ok(diff_ref)
}

fn turn_start_metadata(cwd: &Path, start_ref: &str) -> anyhow::Result<TurnStartMetadata> {
    // `git log -1` reads the message without the combined-diff pass `git
    // show -s` still runs per parent — turn-start snapshots carry one parent
    // per repository ref, so `show` scales with ref count here.
    let message = git_output(cwd, ["log", "-1", "--format=%B", start_ref])?;
    let encoded = message
        .lines()
        .find_map(|line| line.strip_prefix(TURN_START_METADATA_PREFIX))
        .ok_or_else(|| anyhow!("turn starting checkpoint metadata is unavailable"))?;
    serde_json::from_str(encoded).context("invalid turn starting checkpoint metadata")
}

fn target_branch_start(
    cwd: &Path,
    start_ref: &str,
    metadata: &TurnStartMetadata,
    end_head: Option<&str>,
    end_branch: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(branch) = end_branch
        && let Some(commit) = metadata.refs.get(branch)
    {
        return Ok(commit.clone());
    }
    let Some(end_head) = end_head else {
        return empty_tree_commit(cwd);
    };
    // Everything the turn started from is excluded by name — the snapshot's
    // own capped parent list cannot carry the whole set on its own. The revs
    // go over stdin so a very ref-heavy repository stays inside the spawn
    // limit.
    let input = format!(
        "{end_head}\n--not\n{}",
        turn_start_exclusions(start_ref, metadata)
    );
    let new_commits = git_stdin(
        cwd,
        ["rev-list", "--first-parent", "--reverse", "--stdin"],
        input.as_bytes(),
    )?;
    let Some(first_new_commit) = new_commits.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(end_head.to_owned());
    };
    resolve_ref(cwd, &format!("{first_new_commit}^1")).map_or_else(|| empty_tree_commit(cwd), Ok)
}

fn turn_start_exclusions(start: &str, metadata: &TurnStartMetadata) -> String {
    let mut exclusions = format!("{start}\n");
    for commit in metadata.head.iter().chain(metadata.refs.values()) {
        exclusions.push_str(commit);
        exclusions.push('\n');
    }
    exclusions
}

fn virtual_branch_start(
    cwd: &Path,
    start_ref: &str,
    start_head: Option<&str>,
    target_base: &str,
) -> anyhow::Result<String> {
    let Some(start_head) = start_head else {
        return Ok(target_base.to_owned());
    };
    if start_head == target_base {
        return resolve_ref(cwd, start_ref)
            .ok_or_else(|| anyhow!("turn starting checkpoint `{start_ref}` is unavailable"));
    }
    if git_output(cwd, ["diff", "--name-only", start_head, start_ref])?
        .trim()
        .is_empty()
    {
        return Ok(target_base.to_owned());
    }

    // Recreate the state Git would have after carrying the user's pre-turn
    // dirty files onto the target branch. Comparing against the raw target tip
    // would otherwise attribute those already-present edits to the response.
    let output = git_output(
        cwd,
        [
            "merge-tree",
            "--write-tree",
            "--merge-base",
            start_head,
            target_base,
            start_ref,
        ],
    )?;
    let tree = output
        .lines()
        .next()
        .map(str::trim)
        .filter(|tree| !tree.is_empty())
        .ok_or_else(|| anyhow!("git merge-tree returned no tree"))?;
    commit_tree(cwd, tree, "Goddard turn diff base", &[])
}

fn empty_tree_commit(cwd: &Path) -> anyhow::Result<String> {
    commit_tree(cwd, EMPTY_TREE, "Goddard empty turn diff base", &[])
}

fn commit_tree(
    cwd: &Path,
    tree: &str,
    message: &str,
    parents: &[String],
) -> anyhow::Result<String> {
    let mut arguments = vec![
        "commit-tree".to_owned(),
        tree.to_owned(),
        "-m".to_owned(),
        message.to_owned(),
    ];
    for parent in parents {
        arguments.push("-p".to_owned());
        arguments.push(parent.clone());
    }
    let commit = git_with_identity(cwd, &arguments)?.trim().to_owned();
    if commit.is_empty() {
        bail!("git commit-tree returned no object id");
    }
    Ok(commit)
}

pub fn restore_ref(cwd: &Path, git_ref: &str) -> anyhow::Result<()> {
    let commit = resolve_ref(cwd, git_ref)
        .ok_or_else(|| anyhow!("checkpoint `{git_ref}` is unavailable"))?;
    git_output(
        cwd,
        [
            "restore",
            "--source",
            &commit,
            "--worktree",
            "--staged",
            "--",
            ".",
        ],
    )?;
    git_output(cwd, ["clean", "-fd", "--", "."])?;
    if has_head(cwd) {
        git_output(cwd, ["reset", "--quiet", "--", "."])?;
    }
    Ok(())
}

pub fn has_ref(cwd: &Path, git_ref: &str) -> bool {
    resolve_ref(cwd, git_ref).is_some()
}

/// Every turn count that has a checkpoint ref for `session_id`, resolved with
/// a single `git for-each-ref` instead of one `git rev-parse` per turn.
pub fn session_turn_refs(cwd: &Path, session_id: Uuid) -> HashSet<usize> {
    session_checkpoint_ref_commits(cwd, session_id)
        .turns
        .into_keys()
        .collect()
}

pub fn delete_ref(cwd: &Path, git_ref: &str) -> anyhow::Result<()> {
    let output = timed_git_output(
        crate::command_env::search_path_command("git")
            .args(["update-ref", "-d", git_ref])
            .current_dir(cwd),
    )
    .with_context(|| format!("failed to delete checkpoint `{git_ref}`"))?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("{}", command_error(&output))
    }
}

pub fn delete_turn_refs_after(
    cwd: &Path,
    session_id: Uuid,
    retained_turn_count: usize,
    previous_turn_count: usize,
) -> anyhow::Result<()> {
    let mut commands = String::new();
    for turn_count in retained_turn_count + 1..=previous_turn_count {
        commands.push_str(&format!(
            "delete {}\ndelete {}\ndelete {}\ndelete {}\n",
            checkpoint_ref(session_id, turn_count),
            turn_start_ref(session_id, turn_count),
            turn_diff_base_ref(session_id, turn_count),
            turn_base_ref(session_id, turn_count)
        ));
    }
    update_refs(cwd, commands)
}

pub fn delete_session_refs(
    cwd: &Path,
    session_id: Uuid,
    last_turn_count: usize,
) -> anyhow::Result<()> {
    let mut commands = String::new();
    for turn_count in 0..=last_turn_count {
        commands.push_str(&format!(
            "delete {}\n",
            checkpoint_ref(session_id, turn_count)
        ));
        if turn_count > 0 {
            commands.push_str(&format!(
                "delete {}\ndelete {}\ndelete {}\n",
                turn_start_ref(session_id, turn_count),
                turn_diff_base_ref(session_id, turn_count),
                turn_base_ref(session_id, turn_count)
            ));
        }
    }
    update_refs(cwd, commands)
}

/// Delete every checkpoint ref owned by a session without requiring a client
/// to know how many turns are stored. This is the remote-safe deletion path:
/// the daemon enumerates its own repository refs as the authority.
pub fn delete_all_session_refs(cwd: &Path, session_id: Uuid) -> anyhow::Result<()> {
    let refs = session_checkpoint_ref_commits(cwd, session_id);
    let mut commands = String::new();
    append_session_ref_deletes(&mut commands, session_id, refs);
    update_refs(cwd, commands)
}

/// Reclaim expired sessions in bounded groups. If a group fails, retain the
/// per-session failure isolation of ordinary checkpoint removal.
pub fn delete_expired_session_refs(cwd: &Path, session_ids: &[Uuid]) {
    const BATCH_SIZE: usize = 32;
    for batch in session_ids.chunks(BATCH_SIZE) {
        if batch.len() > 1 && delete_session_ref_batch(cwd, batch).is_ok() {
            continue;
        }
        for session_id in batch {
            let _ = delete_all_session_refs(cwd, *session_id);
        }
    }
}

fn delete_session_ref_batch(cwd: &Path, session_ids: &[Uuid]) -> anyhow::Result<()> {
    let mut commands = String::new();
    for (id, refs) in list_session_checkpoint_refs(cwd, session_ids)? {
        append_session_ref_deletes(&mut commands, id, refs);
    }
    update_refs(cwd, commands)
}

fn append_session_ref_deletes(
    commands: &mut String,
    session_id: Uuid,
    refs: SessionCheckpointRefs,
) {
    for turn_count in refs.turns.keys() {
        commands.push_str(&format!(
            "delete {}\n",
            checkpoint_ref(session_id, *turn_count)
        ));
    }
    for turn_count in refs.starts.keys() {
        commands.push_str(&format!(
            "delete {}\n",
            turn_start_ref(session_id, *turn_count)
        ));
    }
    for turn_count in refs.diff_bases.keys() {
        commands.push_str(&format!(
            "delete {}\n",
            turn_diff_base_ref(session_id, *turn_count)
        ));
    }
    for turn_count in refs.bases.keys() {
        commands.push_str(&format!(
            "delete {}\n",
            turn_base_ref(session_id, *turn_count)
        ));
    }
}

pub fn copy_session_refs(
    cwd: &Path,
    source_session_id: Uuid,
    target_session_id: Uuid,
    through_turn_count: usize,
) -> anyhow::Result<()> {
    if !is_git_repository(cwd) {
        return Ok(());
    }

    let source = session_checkpoint_ref_commits(cwd, source_session_id);
    let mut commands = String::new();
    for turn_count in 0..=through_turn_count {
        if let Some(commit) = source.turns.get(&turn_count) {
            commands.push_str(&format!(
                "update {} {commit}\n",
                checkpoint_ref(target_session_id, turn_count)
            ));
        }
        if turn_count == 0 {
            continue;
        }
        if let Some(commit) = source.starts.get(&turn_count) {
            commands.push_str(&format!(
                "update {} {commit}\n",
                turn_start_ref(target_session_id, turn_count)
            ));
        }
        if let Some(commit) = source.diff_bases.get(&turn_count) {
            commands.push_str(&format!(
                "update {} {commit}\n",
                turn_diff_base_ref(target_session_id, turn_count)
            ));
        }
        if let Some(commit) = source.bases.get(&turn_count) {
            commands.push_str(&format!(
                "update {} {commit}\n",
                turn_base_ref(target_session_id, turn_count)
            ));
        }
    }
    update_refs(cwd, commands)
}

#[derive(Default)]
struct SessionCheckpointRefs {
    turns: HashMap<usize, String>,
    starts: HashMap<usize, String>,
    diff_bases: HashMap<usize, String>,
    bases: HashMap<usize, String>,
}

impl SessionCheckpointRefs {
    fn insert_turn_ref(&mut self, suffix: &str, commit: &str) {
        let (turn_count, refs) = if let Some(turn_count) = suffix.strip_prefix("base-") {
            (turn_count, &mut self.bases)
        } else if let Some(turn_count) = suffix.strip_prefix("start-") {
            (turn_count, &mut self.starts)
        } else if let Some(turn_count) = suffix.strip_prefix("diff-") {
            (turn_count, &mut self.diff_bases)
        } else {
            (suffix, &mut self.turns)
        };
        if let Ok(turn_count) = turn_count.parse() {
            refs.insert(turn_count, commit.to_owned());
        }
    }
}

/// Every checkpoint ref for `session_id`, resolved in one `git for-each-ref`.
fn session_checkpoint_ref_commits(cwd: &Path, session_id: Uuid) -> SessionCheckpointRefs {
    list_session_checkpoint_refs(cwd, &[session_id])
        .ok()
        .and_then(|mut refs| refs.remove(&session_id))
        .unwrap_or_default()
}

fn list_session_checkpoint_refs(
    cwd: &Path,
    session_ids: &[Uuid],
) -> anyhow::Result<HashMap<Uuid, SessionCheckpointRefs>> {
    let prefixes = session_ids
        .iter()
        .map(|id| (format!("refs/waku/session-{id}"), *id))
        .collect::<HashMap<_, _>>();
    let args = [
        "for-each-ref".to_owned(),
        "--format=%(refname) %(objectname)".to_owned(),
    ]
    .into_iter()
    .chain(prefixes.keys().map(|prefix| format!("{prefix}-turn-*")));
    let output = git_output(cwd, args)?;
    let mut refs = HashMap::<Uuid, SessionCheckpointRefs>::new();
    for line in output.lines() {
        let Some((refname, commit)) = line.split_once(' ') else {
            continue;
        };
        let Some((prefix, suffix)) = refname.split_once("-turn-") else {
            continue;
        };
        if let Some(id) = prefixes.get(prefix) {
            refs.entry(*id).or_default().insert_turn_ref(suffix, commit);
        }
    }
    Ok(refs)
}

/// Applies a batch of ref updates through one `git update-ref --stdin`.
///
/// Deleting a fifty-turn session's checkpoints was fifty `git` invocations run
/// serially on the thread that had just been asked to remove the session. The
/// batch form is one process, and it is atomic: either the whole set applies or
/// none of it does. Deleting a ref that is already gone is not an error.
///
/// Checkpoint ref names are generated, never user text, so they cannot contain
/// the space or newline this line-oriented format delimits on.
fn update_refs(cwd: &Path, commands: String) -> anyhow::Result<()> {
    if commands.is_empty() {
        return Ok(());
    }
    let mut command = crate::command_env::search_path_command("git");
    command
        .args(["update-ref", "--stdin"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = timed_git_input_output(&mut command, Some(commands.as_bytes()))?;
    if output.status.success() {
        Ok(())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn diff_files(cwd: &Path, from_ref: &str, to_ref: &str) -> anyhow::Result<Vec<CheckpointFile>> {
    let output = git_output(cwd, ["diff", "--numstat", from_ref, to_ref, "--", "."])?;
    let mut files = Vec::new();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let mut columns = line.splitn(3, '\t');
        let additions = columns.next().unwrap_or("0").parse().unwrap_or(0);
        let deletions = columns.next().unwrap_or("0").parse().unwrap_or(0);
        let Some(path) = columns.next() else {
            continue;
        };
        files.push(CheckpointFile {
            path: path.to_owned(),
            additions,
            deletions,
        });
    }
    Ok(files)
}

fn is_git_repository(cwd: &Path) -> bool {
    timed_git_output(
        crate::command_env::search_path_command("git")
            .args(["rev-parse", "--is-inside-work-tree"])
            .current_dir(cwd),
    )
    .is_ok_and(|output| output.status.success())
}

fn symbolic_head(cwd: &Path) -> Option<String> {
    let output = timed_git_output(
        crate::command_env::search_path_command("git")
            .args(["symbolic-ref", "--quiet", "HEAD"])
            .current_dir(cwd),
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|branch| !branch.is_empty())
}

fn repository_refs(cwd: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let output = git_output(
        cwd,
        [
            "for-each-ref",
            "--format=%(refname)%09%(objecttype)%09%(objectname)%09%(*objecttype)%09%(*objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let mut fields = line.trim().split('\t');
            let refname = fields.next()?;
            let object_type = fields.next()?;
            let object = fields.next()?;
            let peeled_type = fields.next().unwrap_or_default();
            let peeled = fields.next().unwrap_or_default();
            let commit = if object_type == "commit" {
                object
            } else if peeled_type == "commit" {
                peeled
            } else {
                return None;
            };
            (!refname.is_empty() && !commit.is_empty())
                .then(|| (refname.to_owned(), commit.to_owned()))
        })
        .collect())
}

fn has_head(cwd: &Path) -> bool {
    timed_git_output(
        crate::command_env::search_path_command("git")
            .args(["rev-parse", "--verify", "HEAD"])
            .current_dir(cwd),
    )
    .is_ok_and(|output| output.status.success())
}

fn resolve_ref(cwd: &Path, git_ref: &str) -> Option<String> {
    let output = timed_git_output(
        crate::command_env::search_path_command("git")
            .args(["rev-parse", "--verify", &format!("{git_ref}^{{commit}}")])
            .current_dir(cwd),
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn git_output<I, S>(cwd: &Path, args: I) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = timed_git_output(
        crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd),
    )?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn git_with_index<I, S>(cwd: &Path, index: &Path, args: I) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = git_with_index_output(cwd, index, args)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_with_index_output<I, S>(cwd: &Path, index: &Path, args: I) -> anyhow::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = timed_git_output(
        crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_INDEX_FILE", index),
    )?;
    if output.status.success() {
        Ok(output)
    } else {
        bail!("{}", command_error(&output))
    }
}

fn git_stdin<I, S>(cwd: &Path, args: I, input: &[u8]) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_with_optional_index_input(cwd, None, args, input)
}

fn git_with_index_input<I, S>(
    cwd: &Path,
    index: &Path,
    args: I,
    input: &[u8],
) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_with_optional_index_input(cwd, Some(index), args, input)
}

fn git_with_optional_index_input<I, S>(
    cwd: &Path,
    index: Option<&Path>,
    args: I,
    input: &[u8],
) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = git_with_optional_index_input_output(cwd, index, args, input)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

fn git_with_index_input_output<I, S>(
    cwd: &Path,
    index: &Path,
    args: I,
    input: &[u8],
) -> anyhow::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_with_optional_index_input_output(cwd, Some(index), args, input)
}

fn git_with_optional_index_input_output<I, S>(
    cwd: &Path,
    index: Option<&Path>,
    args: I,
    input: &[u8],
) -> anyhow::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = crate::command_env::search_path_command("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = timed_git_input_output(&mut command, Some(input))?;
    Ok(output)
}

fn git_with_identity<I, S>(cwd: &Path, args: I) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_with_environment(cwd, None, args, true)
}

fn git_with_environment<I, S>(
    cwd: &Path,
    index: Option<&Path>,
    args: I,
    identity: bool,
) -> anyhow::Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = crate::command_env::search_path_command("git");
    command.args(args).current_dir(cwd);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if identity {
        command
            .env("GIT_AUTHOR_NAME", "Goddard")
            .env("GIT_AUTHOR_EMAIL", "waku@localhost")
            .env("GIT_COMMITTER_NAME", "Goddard")
            .env("GIT_COMMITTER_EMAIL", "waku@localhost");
    }
    let output = timed_git_output(&mut command)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        bail!("{}", command_error(&output))
    }
}

/// Runs a configured `git` command under the remaining capture deadline.
fn timed_git_output(command: &mut crate::command_env::Proc) -> anyhow::Result<Output> {
    timed_git_input_output(command, None)
}

fn timed_git_input_output(
    command: &mut crate::command_env::Proc,
    input: Option<&[u8]>,
) -> anyhow::Result<Output> {
    let started = std::time::Instant::now();
    let remaining = remaining_capture_time()?;
    let deadline = started + remaining.unwrap_or(crate::process::MUTATION_TIMEOUT);
    let diagnostic = command.get_args().next().is_some_and(|arg| {
        matches!(
            arg.to_str(),
            Some("add" | "read-tree" | "update-ref" | "reset" | "checkout")
        )
    });
    let stdout = if diagnostic {
        crate::process::OutputLimit::Prefix(crate::process::MAX_DIAGNOSTIC_BYTES)
    } else {
        crate::process::OutputLimit::Exact(crate::process::MAX_METADATA_BYTES)
    };
    let cancellation = TURN_CAPTURE_CANCELLATION.with(|current| current.borrow().clone());
    let output = match crate::process::output_cancellable(
        command,
        deadline,
        stdout,
        input,
        cancellation.as_deref(),
    ) {
        Ok(output) => output,
        Err(crate::process::CaptureError::Deadline) if remaining.is_some() => {
            return Err(TurnCaptureDeadlineExceeded.into());
        }
        Err(error) => return Err(error.into()),
    };
    Ok(output)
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

    fn git_ok(cwd: &Path, args: &[&str]) {
        let status = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    fn git_text(cwd: &Path, args: &[&str]) -> String {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn git_path_exists(cwd: &Path, spec: &str) -> bool {
        crate::command_env::search_path_command("git")
            .args(["cat-file", "-e", spec])
            .current_dir(cwd)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn diverged_repository() -> PathBuf {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet", "--initial-branch=main"]);
        git_ok(&directory, &["config", "user.name", "Goddard Test"]);
        git_ok(&directory, &["config", "user.email", "waku@example.com"]);
        fs::write(directory.join("shared.txt"), "shared\n").unwrap();
        git_ok(&directory, &["add", "shared.txt"]);
        git_ok(&directory, &["commit", "--quiet", "-m", "baseline"]);

        git_ok(&directory, &["switch", "--quiet", "-c", "feature"]);
        fs::write(directory.join("feature-only.txt"), "feature\n").unwrap();
        fs::write(directory.join("target.txt"), "feature baseline\n").unwrap();
        git_ok(&directory, &["add", "feature-only.txt", "target.txt"]);
        git_ok(&directory, &["commit", "--quiet", "-m", "feature"]);

        git_ok(&directory, &["switch", "--quiet", "main"]);
        fs::write(directory.join("main-only.txt"), "main\n").unwrap();
        git_ok(&directory, &["add", "main-only.txt"]);
        git_ok(&directory, &["commit", "--quiet", "-m", "main"]);
        directory
    }

    #[test]
    fn session_turn_refs_lists_the_sessions_checkpoints_in_one_call() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        let other = Uuid::new_v4();
        capture_turn(&directory, session, 0).unwrap();
        capture_turn(&directory, session, 2).unwrap();
        capture_turn(&directory, other, 5).unwrap();

        assert_eq!(
            session_turn_refs(&directory, session),
            HashSet::from([0, 2])
        );
        assert_eq!(session_turn_refs(&directory, other), HashSet::from([5]));
        assert!(session_turn_refs(&directory, Uuid::new_v4()).is_empty());
        fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn expired_session_batch_removes_only_owned_checkpoint_refs() {
        let directory = diverged_repository();
        let expired = [Uuid::new_v4(), Uuid::new_v4()];
        let current = Uuid::new_v4();
        let retained = [
            checkpoint_ref(current, 1),
            format!("refs/waku/session-{}-turn-custom", expired[0]),
        ];
        let refs = expired.into_iter().flat_map(|id| {
            [
                checkpoint_ref(id, 1),
                turn_start_ref(id, 1),
                turn_diff_base_ref(id, 1),
                turn_base_ref(id, 1),
            ]
        });
        for reference in refs.chain(retained.iter().cloned()) {
            git_ok(&directory, &["update-ref", &reference, "HEAD"]);
        }

        delete_expired_session_refs(&directory, &expired);
        delete_expired_session_refs(&directory, &expired);
        let remaining = git_text(
            &directory,
            &["for-each-ref", "--format=%(refname)", "refs/waku/"],
        );
        assert_eq!(
            remaining.lines().collect::<HashSet<_>>(),
            retained.iter().map(String::as_str).collect()
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    /// Deletes and copies go through one batched `git update-ref --stdin`
    /// rather than a process per turn, so the semantics the loop used to give
    /// for free — gaps are skipped, an already-missing ref is not an error —
    /// are worth pinning down.
    #[test]
    fn refs_are_deleted_and_copied_in_batches() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn(&directory, session, 0).unwrap();
        capture_turn_start(&directory, session, 1).unwrap();
        capture_turn(&directory, session, 1).unwrap();
        capture_turn(&directory, session, 3).unwrap();
        capture_ref(&directory, &turn_start_ref(session, 3)).unwrap();
        capture_ref(&directory, &turn_diff_base_ref(session, 3)).unwrap();

        // Turn 2 was never captured; the batch must tolerate the gap.
        let fork = Uuid::new_v4();
        copy_session_refs(&directory, session, fork, 3).unwrap();
        assert_eq!(
            session_turn_refs(&directory, fork),
            HashSet::from([0, 1, 3]),
            "a copy carries every ref the source actually has"
        );
        assert_eq!(
            resolve_ref(&directory, &checkpoint_ref(fork, 1)),
            resolve_ref(&directory, &checkpoint_ref(session, 1)),
            "and points at the same commit"
        );
        assert_eq!(
            resolve_ref(&directory, &turn_start_ref(fork, 1)),
            resolve_ref(&directory, &turn_start_ref(session, 1)),
            "the turn's distinct starting snapshot is copied too"
        );
        assert_eq!(
            resolve_ref(&directory, &turn_diff_base_ref(fork, 1)),
            resolve_ref(&directory, &turn_diff_base_ref(session, 1)),
            "the branch-aware review base is copied too"
        );
        assert_eq!(
            resolve_ref(&directory, &turn_base_ref(fork, 1)),
            resolve_ref(&directory, &turn_base_ref(session, 1)),
            "and the cheap head marker follows it"
        );

        delete_turn_refs_after(&directory, session, 1, 3).unwrap();
        assert_eq!(
            session_turn_refs(&directory, session),
            HashSet::from([0, 1]),
            "everything after the retained turn goes, missing ones included"
        );
        assert!(!has_ref(&directory, &turn_start_ref(session, 3)));
        assert!(!has_ref(&directory, &turn_diff_base_ref(session, 3)));
        assert!(!has_ref(&directory, &turn_base_ref(session, 3)));

        delete_session_refs(&directory, fork, 3).unwrap();
        assert!(
            session_turn_refs(&directory, fork).is_empty(),
            "and a session's whole set goes in one call"
        );
        assert!(!has_ref(&directory, &turn_start_ref(fork, 1)));
        assert!(!has_ref(&directory, &turn_diff_base_ref(fork, 1)));
        assert!(!has_ref(&directory, &turn_base_ref(fork, 1)));

        // Nothing left to remove is a no-op, not a failure.
        delete_session_refs(&directory, fork, 3).unwrap();
        fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn capture_diffs_against_the_head_marker_when_the_start_snapshot_is_missing() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn_start(&directory, session, 1).unwrap();

        // A start capture that dies late — request timeout, daemon crash —
        // leaves the cheap head marker without the full start snapshot or
        // the usual turn-0 baseline. Both go away here.
        delete_ref(&directory, &turn_start_ref(session, 1)).unwrap();
        delete_ref(&directory, &checkpoint_ref(session, 0)).unwrap();

        fs::write(directory.join("tracked.txt"), "changed\n").unwrap();
        fs::write(directory.join("new.txt"), "added\n").unwrap();

        let checkpoint = capture_turn(&directory, session, 1).unwrap();
        assert_eq!(checkpoint.status, CheckpointStatus::Ready);
        assert!(
            checkpoint
                .files
                .iter()
                .any(|file| file.path == "tracked.txt"),
            "edits still diff against the pre-turn head"
        );
        assert!(
            checkpoint.files.iter().any(|file| file.path == "new.txt"),
            "and so do files the turn created"
        );
        fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn captures_diffs_and_restores_tracked_and_untracked_files() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        git_ok(&directory, &["config", "core.autocrlf", "false"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session_id = Uuid::new_v4();
        let baseline = capture_turn(&directory, session_id, 0).unwrap();
        assert_eq!(baseline.status, CheckpointStatus::Ready);

        fs::write(directory.join("tracked.txt"), "changed\n").unwrap();
        fs::write(directory.join("new.txt"), "new\n").unwrap();
        fs::write(directory.join("already-staged.txt"), "staged\n").unwrap();
        fs::create_dir_all(directory.join("nested/deeper")).unwrap();
        fs::write(directory.join("nested/deeper/inner.txt"), "inner\n").unwrap();
        git_ok(&directory, &["add", "already-staged.txt"]);
        let turn = capture_turn(&directory, session_id, 1).unwrap();
        assert_eq!(turn.files.len(), 4);
        assert!(turn.totals_are_current());
        assert_eq!(
            turn.additions,
            turn.files.iter().map(|file| file.additions).sum::<u64>()
        );
        assert_eq!(
            turn.deletions,
            turn.files.iter().map(|file| file.deletions).sum::<u64>()
        );
        assert_eq!(
            git_text(&directory, &["diff", "--cached", "--name-only"]),
            "already-staged.txt"
        );

        let fork_session_id = Uuid::new_v4();
        copy_session_refs(&directory, session_id, fork_session_id, 1).unwrap();
        assert_eq!(
            resolve_ref(&directory, &checkpoint_ref(fork_session_id, 0)),
            resolve_ref(&directory, &checkpoint_ref(session_id, 0))
        );
        assert_eq!(
            resolve_ref(&directory, &checkpoint_ref(fork_session_id, 1)),
            resolve_ref(&directory, &checkpoint_ref(session_id, 1))
        );

        fs::write(directory.join("tracked.txt"), "later\n").unwrap();
        fs::remove_file(directory.join("new.txt")).unwrap();
        fs::remove_dir_all(directory.join("nested")).unwrap();
        fs::write(directory.join("discard.txt"), "discard\n").unwrap();
        restore_ref(&directory, &turn.git_ref).unwrap();

        assert_eq!(
            fs::read_to_string(directory.join("tracked.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(
            fs::read_to_string(directory.join("new.txt")).unwrap(),
            "new\n"
        );
        assert_eq!(
            fs::read_to_string(directory.join("nested/deeper/inner.txt")).unwrap(),
            "inner\n"
        );
        assert!(!directory.join("discard.txt").exists());

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn later_turn_start_reuses_the_cached_tree_with_existing_uncommitted_files() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn_start(&directory, session, 1).unwrap();
        fs::write(directory.join("preexisting-untracked.txt"), "keep me\n").unwrap();
        let first = capture_turn(&directory, session, 1).unwrap();
        assert!(
            first
                .files
                .iter()
                .any(|file| file.path == "preexisting-untracked.txt")
        );

        capture_turn_start(&directory, session, 2).unwrap();
        assert_eq!(
            git_text(
                &directory,
                &[
                    "show",
                    &format!("{}:preexisting-untracked.txt", turn_start_ref(session, 2)),
                ],
            ),
            "keep me",
            "the next start snapshot must retain the previous uncommitted tree"
        );
        fs::remove_dir_all(directory).ok();
    }

    #[cfg(unix)]
    #[test]
    fn later_turn_start_does_not_rerun_clean_filters_for_unchanged_untracked_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        let filter_log = directory.with_extension("clean-filter.log");
        let filter_log_path = filter_log.display();
        fs::write(
            directory.join("clean-filter.sh"),
            format!("#!/bin/sh\necho clean >> '{filter_log_path}'\ncat\n"),
        )
        .unwrap();
        let mut permissions = fs::metadata(directory.join("clean-filter.sh"))
            .unwrap()
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(directory.join("clean-filter.sh"), permissions).unwrap();
        fs::write(
            directory.join(".gitattributes"),
            "*.filtered filter=counted\n",
        )
        .unwrap();
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(
            &directory,
            &["config", "filter.counted.clean", "./clean-filter.sh"],
        );
        git_ok(&directory, &["config", "filter.counted.smudge", "cat"]);
        git_ok(&directory, &["config", "filter.counted.required", "true"]);
        git_ok(&directory, &["add", "."]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn_start(&directory, session, 1).unwrap();
        fs::write(directory.join("unchanged.filtered"), "filter me\n").unwrap();
        // Keep this fixture outside Git's racy-index window: a file as new
        // as the index may legitimately need its clean filter run again.
        fs::File::options()
            .write(true)
            .open(directory.join("unchanged.filtered"))
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1)),
            )
            .unwrap();
        capture_turn(&directory, session, 1).unwrap();
        let runs_after_end = fs::read_to_string(&filter_log).unwrap().lines().count();
        assert!(
            runs_after_end > 0,
            "staging the new file should run its clean filter"
        );

        capture_turn_start(&directory, session, 2).unwrap();
        assert_eq!(
            fs::read_to_string(&filter_log).unwrap().lines().count(),
            runs_after_end,
            "an unchanged untracked file should come from the cached index tree"
        );
        fs::remove_dir_all(directory).ok();
        fs::remove_file(filter_log).ok();
    }

    #[test]
    fn cached_untracked_files_follow_new_ignore_rules_without_touching_the_worktree() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn_start(&directory, session, 1).unwrap();
        fs::write(directory.join("generated.txt"), "generated\n").unwrap();
        capture_turn(&directory, session, 1).unwrap();
        fs::write(directory.join(".gitignore"), "generated.txt\n").unwrap();

        capture_turn_start(&directory, session, 2).unwrap();
        assert!(!git_path_exists(
            &directory,
            &format!("{}:generated.txt", turn_start_ref(session, 2))
        ));
        assert_eq!(
            fs::read_to_string(directory.join("generated.txt")).unwrap(),
            "generated\n",
            "changing ignore rules must not delete user files"
        );
        fs::remove_dir_all(directory).ok();
    }

    #[cfg(unix)]
    #[test]
    fn turn_capture_timeout_kills_git_and_retries() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        let filter = directory.join("clean-filter.sh");
        let child_pid_file = directory.with_extension("filter-child.pid");
        let write_filter = |body: &str| {
            fs::write(&filter, body).unwrap();
            let mut permissions = fs::metadata(&filter).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&filter, permissions).unwrap();
        };
        write_filter("#!/bin/sh\ncat\n");
        fs::write(
            directory.join(".gitattributes"),
            "*.filtered filter=counted\n",
        )
        .unwrap();
        fs::write(directory.join("payload.filtered"), "baseline\n").unwrap();
        git_ok(
            &directory,
            &["config", "filter.counted.clean", "./clean-filter.sh"],
        );
        git_ok(&directory, &["config", "filter.counted.smudge", "cat"]);
        git_ok(&directory, &["config", "filter.counted.required", "true"]);
        git_ok(&directory, &["add", "."]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn_start(&directory, session, 1).unwrap();
        fs::write(directory.join("payload.filtered"), "changed\n").unwrap();
        let child_pid_path = child_pid_file.display();
        write_filter(&format!(
            "#!/bin/sh\nsleep 60 &\nprintf '%s\\n' \"$!\" > '{child_pid_path}'\nwait\n"
        ));

        let started = Instant::now();
        let error = with_capture_deadline(Duration::from_secs(2), || {
            capture_turn(&directory, session, 1)
        })
        .expect_err("the hanging clean filter should hit the capture deadline");
        assert!(
            error
                .downcast_ref::<TurnCaptureDeadlineExceeded>()
                .is_some(),
            "expected deadline error, got {error:#}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!git_path_exists(&directory, &checkpoint_ref(session, 1)));
        let index = worktree_git_dir(&directory)
            .unwrap()
            .join(CHECKPOINT_INDEX_NAME);
        assert!(!index.with_extension("lock").exists());

        let child_pid = fs::read_to_string(&child_pid_file).unwrap();
        let mut child_stopped = false;
        for _ in 0..40 {
            let state = std::process::Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", child_pid.trim()])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&state.stdout);
            if state.trim().is_empty() || state.trim_start().starts_with('Z') {
                child_stopped = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(child_stopped, "the clean-filter child survived Git timeout");

        write_filter("#!/bin/sh\ncat\n");
        let retried = capture_turn(&directory, session, 1).unwrap();
        assert_eq!(retried.status, CheckpointStatus::Ready);
        assert!(
            retried
                .files
                .iter()
                .any(|file| file.path == "payload.filtered")
        );
        fs::remove_dir_all(directory).ok();
        fs::remove_file(child_pid_file).ok();
    }

    #[test]
    fn switching_to_an_existing_branch_does_not_report_its_history_as_turn_changes() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();

        git_ok(&directory, &["switch", "--quiet", "feature"]);
        let turn = capture_turn(&directory, session_id, 1).unwrap();

        assert!(
            turn.files.is_empty(),
            "a branch switch alone is not a file edit: {:?}",
            turn.files
        );
        assert!(!turn_has_unlanded_commits(&directory, session_id, 1, Some("main")).unwrap());
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn turn_land_requires_a_commit_from_the_turn_that_is_still_unlanded() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        git_ok(&directory, &["switch", "--quiet", "feature"]);
        let pre_turn = git_text(&directory, &["rev-parse", "HEAD"]);
        let can_land =
            |turn| turn_has_unlanded_commits(&directory, session_id, turn, Some("main")).unwrap();

        capture_turn_start(&directory, session_id, 1).unwrap();
        fs::write(directory.join("target.txt"), "uncommitted change\n").unwrap();
        capture_turn(&directory, session_id, 1).unwrap();
        assert!(!can_land(1), "a dirty snapshot is not a commit");

        git_ok(&directory, &["commit", "-qam", "between turns"]);
        assert!(!can_land(1), "a later commit does not belong to the turn");
        capture_turn_start(&directory, session_id, 2).unwrap();
        git_ok(
            &directory,
            &["commit", "-q", "--allow-empty", "-m", "during turn"],
        );
        capture_turn(&directory, session_id, 2).unwrap();
        assert!(can_land(2), "an actual commit need not change the tree");

        git_ok(
            &directory,
            &["commit", "-q", "--allow-empty", "-m", "after turn"],
        );
        assert!(can_land(2), "the turn commit is still reachable");
        git_ok(&directory, &["branch", "-f", "main", "HEAD"]);
        assert!(!can_land(2), "the landing base already contains the commit");
        git_ok(&directory, &["branch", "-f", "main", &pre_turn]);
        git_ok(&directory, &["reset", "--hard", &pre_turn]);
        assert!(!can_land(2), "the checkout no longer contains the commit");

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn switching_between_preexisting_detached_commits_does_not_report_their_history() {
        let directory = diverged_repository();
        let older = git_text(&directory, &["rev-parse", "main^1"]);
        let newer = git_text(&directory, &["rev-parse", "main"]);
        git_ok(&directory, &["switch", "--quiet", "--detach", &older]);
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();

        git_ok(&directory, &["switch", "--quiet", "--detach", &newer]);
        let turn = capture_turn(&directory, session_id, 1).unwrap();

        assert!(
            turn.files.is_empty(),
            "a detached checkout alone is not a file edit: {:?}",
            turn.files
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn branch_switch_reports_only_changes_made_on_the_target_branch() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();

        git_ok(&directory, &["switch", "--quiet", "feature"]);
        fs::write(directory.join("target.txt"), "changed during turn\n").unwrap();
        git_ok(&directory, &["add", "target.txt"]);
        git_ok(&directory, &["commit", "--quiet", "-m", "turn change"]);
        fs::write(directory.join("untracked.txt"), "new during turn\n").unwrap();
        let turn = capture_turn(&directory, session_id, 1).unwrap();

        let paths = turn
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(paths, HashSet::from(["target.txt", "untracked.txt"]));
        assert!(!paths.contains("feature-only.txt"));
        assert!(!paths.contains("main-only.txt"));
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_branch_created_during_the_turn_uses_its_creation_point_as_the_diff_base() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();

        git_ok(&directory, &["switch", "--quiet", "-c", "new-branch"]);
        fs::write(directory.join("shared.txt"), "changed on new branch\n").unwrap();
        git_ok(&directory, &["add", "shared.txt"]);
        git_ok(
            &directory,
            &["commit", "--quiet", "-m", "new branch change"],
        );
        let turn = capture_turn(&directory, session_id, 1).unwrap();

        assert_eq!(turn.files.len(), 1);
        assert_eq!(turn.files[0].path, "shared.txt");
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn dirty_files_carried_across_a_branch_switch_remain_part_of_the_starting_state() {
        let directory = diverged_repository();
        fs::write(directory.join("shared.txt"), "already dirty\n").unwrap();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();

        git_ok(&directory, &["switch", "--quiet", "feature"]);
        let turn = capture_turn(&directory, session_id, 1).unwrap();

        assert!(
            turn.files.is_empty(),
            "pre-turn dirty state carried by Git is not a response edit: {:?}",
            turn.files
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn each_turn_uses_its_own_start_snapshot() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();
        fs::create_dir_all(directory.join("nested")).unwrap();
        fs::write(directory.join("nested/first-turn.txt"), "first\n").unwrap();
        let first = capture_turn(&directory, session_id, 1).unwrap();
        assert_eq!(first.files.len(), 1);
        assert_eq!(first.files[0].path, "nested/first-turn.txt");

        fs::write(directory.join("between-turns.txt"), "external\n").unwrap();
        capture_turn_start(&directory, session_id, 2).unwrap();
        fs::write(directory.join("second-turn.txt"), "second\n").unwrap();
        let second = capture_turn(&directory, session_id, 2).unwrap();

        assert_eq!(second.files.len(), 1);
        assert_eq!(second.files[0].path, "second-turn.txt");
        fs::remove_dir_all(directory).ok();
    }

    /// `git add` rejects any explicit pathspec beneath an ignored directory —
    /// even a committed file, where ignore rules do not apply — so the
    /// snapshot has to stage tracked changes through `add -u` while ignored
    /// untracked files still stay out.
    #[test]
    fn tracked_files_under_an_ignored_directory_still_capture() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        git_ok(&directory, &["config", "user.name", "Goddard Test"]);
        git_ok(&directory, &["config", "user.email", "waku@example.com"]);
        fs::write(directory.join(".gitignore"), "vendor/\n").unwrap();
        fs::create_dir_all(directory.join("vendor")).unwrap();
        fs::write(directory.join("vendor/lib.js"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "-f", "vendor/lib.js"]);
        git_ok(&directory, &["add", ".gitignore"]);
        git_ok(&directory, &["commit", "--quiet", "-m", "baseline"]);

        fs::write(directory.join("vendor/lib.js"), "changed\n").unwrap();
        fs::write(directory.join("vendor/ignored-new.js"), "ignored\n").unwrap();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();
        let first = capture_turn(&directory, session_id, 1).unwrap();

        let start_ref = turn_start_ref(session_id, 1);
        assert_eq!(
            git_output(&directory, ["show", &format!("{start_ref}:vendor/lib.js")]).unwrap(),
            "changed\n"
        );
        assert!(
            !git_path_exists(&directory, &format!("{start_ref}:vendor/ignored-new.js")),
            "ignored untracked files must not enter the snapshot"
        );
        assert!(
            first.files.is_empty(),
            "the pre-turn ignored-dir edit belongs to the starting state: {:?}",
            first.files
        );

        capture_turn_start(&directory, session_id, 2).unwrap();
        fs::write(directory.join("vendor/lib.js"), "changed during turn\n").unwrap();
        let second = capture_turn(&directory, session_id, 2).unwrap();
        assert_eq!(second.files.len(), 1);
        assert_eq!(second.files[0].path, "vendor/lib.js");
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn untouched_later_turn_reuses_its_starting_snapshot() {
        let directory = diverged_repository();
        let session_id = Uuid::new_v4();
        capture_turn_start(&directory, session_id, 1).unwrap();
        fs::write(directory.join("first-turn.txt"), "first\n").unwrap();
        capture_turn(&directory, session_id, 1).unwrap();

        capture_turn_start(&directory, session_id, 2).unwrap();
        let checkpoint = capture_untouched_turn(&directory, session_id, 2)
            .unwrap()
            .unwrap();
        assert!(checkpoint.files.is_empty());
        assert_eq!(
            resolve_ref(&directory, &checkpoint.git_ref),
            resolve_ref(&directory, &turn_start_ref(session_id, 2))
        );
        assert_eq!(
            git_output(
                &directory,
                ["show", &format!("{}:first-turn.txt", checkpoint.git_ref)]
            )
            .unwrap(),
            "first\n"
        );

        capture_turn_start(&directory, session_id, 3).unwrap();
        git_ok(&directory, &["switch", "--quiet", "feature"]);
        assert!(
            capture_untouched_turn(&directory, session_id, 3)
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(directory).ok();
    }

    /// A clean worktree commits HEAD's tree outright — the snapshot skips the
    /// index write and the hash entirely.
    #[test]
    fn a_clean_worktree_snapshots_the_head_tree() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        let checkpoint = capture_turn(&directory, session, 0).unwrap();
        assert_eq!(checkpoint.status, CheckpointStatus::Ready);
        assert_eq!(
            git_text(
                &directory,
                &["rev-parse", &format!("{}^{{tree}}", checkpoint.git_ref)]
            ),
            git_text(&directory, &["rev-parse", "HEAD^{tree}"]),
            "a clean worktree's snapshot is HEAD's tree"
        );
        fs::remove_dir_all(directory).ok();
    }

    /// A stale or corrupt side index must not fail the capture — it is
    /// rebuilt once from scratch before the error reaches the caller.
    #[test]
    fn a_corrupt_side_index_rebuilds_itself() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("tracked.txt"), "baseline\n").unwrap();
        git_ok(&directory, &["add", "tracked.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        fs::write(directory.join("tracked.txt"), "first change\n").unwrap();
        capture_turn(&directory, session, 0).unwrap();
        let index = worktree_git_dir(&directory)
            .unwrap()
            .join(CHECKPOINT_INDEX_NAME);
        assert!(index.exists(), "a dirty capture leaves the side index");
        fs::write(&index, b"not an index").unwrap();

        fs::write(directory.join("tracked.txt"), "changed\n").unwrap();
        let turn = capture_turn(&directory, session, 1).unwrap();
        assert_eq!(turn.status, CheckpointStatus::Ready);
        assert_eq!(turn.files.len(), 1);
        assert_eq!(turn.files[0].path, "tracked.txt");
        fs::remove_dir_all(directory).ok();
    }

    /// A deletion committed between captures — the shape a merge or checkout
    /// of upstream work takes when it lands in the worktree — leaves the stale
    /// side index naming a file the new HEAD lacks. The next capture must not
    /// feed that name to `git add`, and the snapshot must not retain the file.
    #[test]
    fn a_deletion_committed_between_captures_neither_fails_nor_lingers() {
        let directory = std::env::temp_dir().join(format!("waku-checkpoints-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        git_ok(&directory, &["init", "--quiet"]);
        fs::write(directory.join("kept.txt"), "kept\n").unwrap();
        fs::write(directory.join("deleted.txt"), "deleted\n").unwrap();
        git_ok(&directory, &["add", "kept.txt", "deleted.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "baseline",
            ],
        );

        let session = Uuid::new_v4();
        capture_turn(&directory, session, 0).unwrap();

        git_ok(&directory, &["rm", "--quiet", "deleted.txt"]);
        git_ok(
            &directory,
            &[
                "-c",
                "user.name=Goddard Test",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "delete",
            ],
        );

        capture_turn_start(&directory, session, 1).unwrap();
        assert!(
            !git_path_exists(
                &directory,
                &format!("{}:deleted.txt", turn_start_ref(session, 1)),
            ),
            "the start snapshot must not retain a file deleted by the new HEAD"
        );

        let turn = capture_turn(&directory, session, 1).unwrap();
        assert_eq!(turn.status, CheckpointStatus::Ready);
        assert!(git_path_exists(
            &directory,
            &format!("{}:kept.txt", turn.git_ref)
        ));
        assert!(!git_path_exists(
            &directory,
            &format!("{}:deleted.txt", turn.git_ref)
        ));
        fs::remove_dir_all(directory).ok();
    }
}
