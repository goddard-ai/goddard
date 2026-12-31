//! Daemon-owned Git commit/push operations and one-shot agent commit-message
//! generation. Every entry point performs process I/O and must run on the
//! background executor; render code consumes only the returned snapshots.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use uuid::Uuid;

use crate::process::CaptureError;

pub use waku_base::ansi::strip_ansi;
pub use waku_protocol::git::{
    AgentInvocation, ArchivePreview, CheckoutStatus, CommitSnapshot as Snapshot, StatusEntry,
};
use waku_protocol::git::{CLAUDE_COMMIT_MODEL, CODEX_COMMIT_MODEL};
use waku_protocol::model::ProviderKind;

const GIT_TIMEOUT: Duration = Duration::from_secs(120);
const CHECKOUT_STATUS_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const AGENT_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_DIFF_BYTES: usize = 96 * 1024;
const MAX_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_STDERR_BYTES: usize = 256 * 1024;
const MAX_ERROR_CHARS: usize = 4_000;

thread_local! {
    /// A checkout-status request can touch several repositories and refs. Give
    /// every Git child it starts the remaining portion of one shared deadline.
    static GIT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

struct GitDeadlineReset(Option<Instant>);

impl Drop for GitDeadlineReset {
    fn drop(&mut self) {
        GIT_DEADLINE.with(|deadline| deadline.set(self.0));
    }
}

// A commit subject is a fixed classification over a diff that is already in the
// prompt, so it does not need — or benefit from — the model the task runs on.
// The pinned model ids live in waku-protocol so clients can display them; the
// pin extends here to the lowest effort each tier's API accepts.
const CLAUDE_COMMIT_EFFORT: &str = "low";
// `codex exec` has no effort flag, so the config override is the only route.
// `none` is the floor: `minimal` is rejected by the API for this model with
// `unsupported_value`, listing `none` as the lowest it accepts.
const CODEX_COMMIT_EFFORT: &str = r#"model_reasoning_effort="none""#;

pub struct CapturedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct ProcessTimedOut(Duration);

impl std::fmt::Display for ProcessTimedOut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "process timed out after {} seconds",
            self.0.as_secs()
        )
    }
}

impl std::error::Error for ProcessTimedOut {}

pub fn inspect(cwd: &Path) -> anyhow::Result<Snapshot> {
    ensure_repository(cwd)?;
    let branch = git_optional_stdout(cwd, &["branch", "--show-current"])?
        .filter(|branch| !branch.is_empty())
        .or_else(|| {
            git_optional_stdout(cwd, &["rev-parse", "--short", "HEAD"])
                .ok()
                .flatten()
        })
        .unwrap_or_else(|| "HEAD".to_owned());
    let status = git_stdout(cwd, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    let (has_staged, has_unstaged) = status_flags(&status);
    let (staged_additions, staged_deletions) = numstat(
        cwd,
        &["diff", "--no-relative", "--cached", "--numstat", "--"],
    )
    .unwrap_or_default();
    let staged = (staged_additions, staged_deletions);
    let (additions, deletions) = if has_unstaged {
        combined_numstat(cwd, has_staged).unwrap_or(staged)
    } else {
        staged
    };
    let can_push = push_target(cwd, &branch)?
        .and_then(|target| {
            git_optional_stdout(cwd, &["rev-list", "--count", &format!("{target}..HEAD")])
                .ok()
                .flatten()
        })
        .and_then(|count| count.parse::<u64>().ok())
        .is_some_and(|count| count > 0)
        || (upstream(cwd)?.is_none() && remote_for_branch(cwd, &branch)?.is_some());
    Ok(Snapshot {
        branch,
        additions,
        deletions,
        staged_additions,
        staged_deletions,
        has_staged,
        has_unstaged,
        can_push,
    })
}

/// Dirty flag plus unpushed-commit count for sidebar badges. All Git children
/// share one deadline so a slow repository cannot hold a status request for
/// minutes. `Ok(None)` outside a work tree. `base` is the worktree's recorded
/// base branch; [`checkout_only_subjects`] uses it to excuse commits whose
/// patch already landed there under a rewritten SHA.
pub fn checkout_status(cwd: &Path, base: Option<&str>) -> anyhow::Result<Option<CheckoutStatus>> {
    checkout_status_with_history(cwd, |_| Ok(checkout_only_subjects(cwd, base)?.len() as u64))
}

/// Inspect the working tree afresh while letting the daemon reuse a verified
/// history count. The callback shares this request's Git deadline.
pub fn checkout_status_with_history(
    cwd: &Path,
    history: impl FnOnce(Instant) -> anyhow::Result<u64>,
) -> anyhow::Result<Option<CheckoutStatus>> {
    let deadline = Instant::now() + CHECKOUT_STATUS_TIMEOUT;
    let previous = GIT_DEADLINE.with(|current| {
        let effective = current
            .get()
            .map_or(deadline, |parent| parent.min(deadline));
        current.replace(Some(effective))
    });
    let _reset = GitDeadlineReset(previous);

    if !is_checkout(cwd)? {
        return Ok(None);
    }
    // Only existence matters for this badge; collapsed untracked directories
    // avoid enumerating every generated file just to answer a boolean.
    let status = git_stdout(
        cwd,
        &["status", "--porcelain=v1", "--untracked-files=normal"],
    )?;
    let unpushed_commits = history(GIT_DEADLINE.with(|current| current.get().unwrap()))?;
    Ok(Some(CheckoutStatus {
        uncommitted_changes: !status.is_empty(),
        unpushed_commits,
    }))
}

fn is_checkout(cwd: &Path) -> anyhow::Result<bool> {
    match fs::metadata(cwd) {
        Ok(metadata) if !metadata.is_dir() => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("could not inspect checkout directory"),
    }
    let output = git_capture(cwd, &["rev-parse", "--is-inside-work-tree"])?;
    if output.status.success() {
        return Ok(output.stdout.trim_ascii() == b"true");
    }
    // Exit 128 also means corruption, unsafe ownership, and permission errors.
    // Only the ordinary repository-discovery miss may clear a cached badge.
    if output.status.code() == Some(128)
        && String::from_utf8_lossy(&output.stderr)
            .starts_with("fatal: not a git repository (or any")
    {
        for ancestor in cwd.ancestors() {
            match fs::symlink_metadata(ancestor.join(".git")) {
                Ok(_) => bail!("Git command failed: {}", command_error(&output)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("could not inspect repository marker"),
            }
        }
        return Ok(false);
    }
    bail!("Git command failed: {}", command_error(&output))
}

/// What archiving a checkout would stash: every dirty working-tree file and
/// the subjects of commits on HEAD no other ref has. `Ok(None)` outside a
/// work tree. A deleted directory has an empty preview: there is nothing
/// left to preserve. `base` is the worktree's recorded base branch.
pub fn archive_preview(cwd: &Path, base: Option<&str>) -> anyhow::Result<Option<ArchivePreview>> {
    inspect_archive(cwd, base, false)
}

/// Check whether both archive preview lists would be empty. A dirty checkout
/// needs preserving regardless of what its commit history contains.
pub fn archive_eligibility(cwd: &Path, base: Option<&str>) -> anyhow::Result<Option<ArchivePreview>> {
    inspect_archive(cwd, base, true)
}

fn inspect_archive(
    cwd: &Path,
    base: Option<&str>,
    eligibility_only: bool,
) -> anyhow::Result<Option<ArchivePreview>> {
    if !cwd
        .try_exists()
        .context("could not inspect archive directory")?
    {
        return Ok(Some(ArchivePreview::default()));
    }
    if !git_optional_stdout(cwd, &["rev-parse", "--is-inside-work-tree"])?
        .is_some_and(|answer| answer == "true")
    {
        return Ok(None);
    }
    let untracked = if eligibility_only {
        "--untracked-files=normal"
    } else {
        "--untracked-files=all"
    };
    let status = git_stdout(cwd, &["status", "--porcelain=v1", untracked])?;
    let mut files = status.lines().filter_map(|line| {
        // Porcelain v1 is "XY <path>"; renames append " -> <original>",
        // which stays part of the shown path.
        let (status, path) = line.split_at_checked(3)?;
        Some(StatusEntry {
            status: status.trim().to_owned(),
            path: path.to_owned(),
        })
    });
    if eligibility_only && let Some(file) = files.next() {
        return Ok(Some(ArchivePreview {
            files: vec![file],
            unpushed_commits: Vec::new(),
        }));
    }
    // Match `checkout_status`: commits only this checkout holds, and none at
    // all when the repository has no remote to push to.
    let unpushed_commits = checkout_only_subjects(cwd, base)?;
    Ok(Some(ArchivePreview {
        files: files.collect(),
        unpushed_commits,
    }))
}

/// Subjects of commits this checkout alone holds: reachable from HEAD but
/// not from any other branch, tag, or remote-tracking ref. The branch the
/// checkout sits on is session-owned and excluded — it cannot vouch for
/// safety — while commits merged into a base branch are already kept. Empty
/// when the repository has no remote: there is nothing to push to.
///
/// Reachability cannot see through a rewrite: when the base branch is
/// rebased, the pre-rewrite chain the checkout still carries is reachable
/// from no ref and every one of its commits would be listed. `git cherry`
/// against the resolved base marks each such commit `-` — its patch already
/// landed under a new SHA — and those are dropped.
pub(crate) fn checkout_only_subjects(
    cwd: &Path,
    base: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    if complete_git_stdout(cwd, &["remote"])?.is_empty()
        || complete_git_optional_stdout(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"])?
            .is_none()
    {
        return Ok(Vec::new());
    }
    checkout_only_subjects_at(
        cwd,
        "HEAD",
        complete_git_optional_stdout(cwd, &["symbolic-ref", "-q", "HEAD"])?.as_deref(),
        CheckoutHistoryBase::Resolve(base),
    )
}

pub(crate) enum CheckoutHistoryBase<'a> {
    Resolve(Option<&'a str>),
    Resolved(Option<&'a str>),
}

pub(crate) fn checkout_only_subjects_at(
    cwd: &Path,
    head: &str,
    head_ref: Option<&str>,
    base: CheckoutHistoryBase<'_>,
) -> anyhow::Result<Vec<String>> {
    let mut args = vec!["log", "--format=%H%x00%s", head, "--not"];
    // `--exclude` before `--branches` takes a name relative to refs/heads.
    let exclude = head_ref
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .map(|branch| format!("--exclude={branch}"));
    if let Some(exclude) = &exclude {
        args.push(exclude.as_str());
    }
    args.extend(["--branches", "--tags", "--remotes"]);
    let plain_log = |args: &[&str]| complete_git_stdout(cwd, args).map(|log| (log, false));
    let (log, includes_parents) = if matches!(base, CheckoutHistoryBase::Resolved(Some(_))) {
        args[1] = "--format=%H%x00%P%x00%s";
        match complete_git_stdout(cwd, &args) {
            Ok(log) => (log, true),
            Err(error)
                if matches!(
                    error.downcast_ref::<CaptureError>(),
                    Some(CaptureError::OutputLimit {
                        stream: "stdout",
                        ..
                    })
                ) =>
            {
                args[1] = "--format=%H%x00%s";
                plain_log(&args)?
            }
            Err(error) => return Err(error),
        }
    } else {
        plain_log(&args)?
    };
    let mut base_is_ancestor = false;
    let mut commits: Vec<(&str, &str)> = log
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter_map(|(sha, entry)| {
            if !includes_parents {
                return Some((sha, entry));
            }
            let (parents, subject) = entry.split_once('\0')?;
            if let CheckoutHistoryBase::Resolved(Some(base)) = base {
                base_is_ancestor |= parents
                    .split_ascii_whitespace()
                    .any(|parent| parent == base);
            }
            Some((sha, subject))
        })
        .filter(|(_, subject)| !subject.trim().is_empty())
        .collect();
    // An ancestor has no base-only patches for `git cherry` to match.
    if !commits.is_empty() && !base_is_ancestor {
        let resolved;
        let base = match base {
            CheckoutHistoryBase::Resolve(base) => {
                resolved = crate::git_panel::land_base(cwd, base)?;
                resolved.as_deref()
            }
            CheckoutHistoryBase::Resolved(base) => base,
        };
        if let Some(base) = base {
            let cherry = complete_git_stdout(cwd, &["cherry", base, head])?;
            let landed: std::collections::HashSet<&str> = cherry
                .lines()
                .filter_map(|line| line.strip_prefix("- "))
                .collect();
            commits.retain(|(sha, _)| !landed.contains(sha));
        }
    }
    Ok(commits
        .into_iter()
        .map(|(_, subject)| subject.to_owned())
        .collect())
}

/// Metadata and history must be complete before they can become cache keys or
/// successful counts. Exact capture rejects overflow before a partial result
/// can be interpreted as a valid count or cache key.
pub(crate) fn complete_git_stdout(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    complete_git_optional_stdout(cwd, args)?
        .ok_or_else(|| anyhow!("Git metadata command did not succeed"))
}

pub(crate) fn complete_git_optional_stdout(
    cwd: &Path,
    args: &[&str],
) -> anyhow::Result<Option<String>> {
    let output = git_capture_exact(cwd, args)?;
    if !output.status.success() {
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        bail!("Git command failed: {}", command_error(&output));
    }
    Ok(Some(
        String::from_utf8(output.stdout)?.trim_end().to_owned(),
    ))
}

pub fn generate_message(
    cwd: &Path,
    include_unstaged: bool,
    invocation: &AgentInvocation,
) -> anyhow::Result<String> {
    let prompt = commit_prompt(cwd, include_unstaged)?;
    let output = agent_oneshot(cwd, &prompt, invocation, "a commit message")?;
    normalize_message(&output).ok_or_else(|| {
        anyhow!(
            "{} returned no commit message",
            invocation.provider.display_name()
        )
    })
}

/// A bounded label for a completed task. The prompt supplies all context and
/// forbids tools so this request cannot alter the task's workspace.
pub fn generate_session_title(
    cwd: &Path,
    current_title: &str,
    user_request: &str,
    completion: &str,
    invocation: &AgentInvocation,
) -> anyhow::Result<String> {
    let prompt = format!(
        "Write a clear, specific title for this task's product goal. Name the capability, fix, or user outcome, preserving the current title's recognizable subject unless the user's goal has genuinely changed. Do not name routine implementation or delivery steps such as rebasing, merging, committing, pushing, running tests, or cleanup. Use the original request, current goal, and chronological recent requests as the primary context; the latest outcome is supporting evidence, not the task's identity. Return exactly one line, at most 80 characters, without quotes, Markdown, or a trailing period. Do not call tools.\n\nCurrent title: {}\nTask context: {}\nLatest outcome: {}",
        current_title.chars().take(160).collect::<String>(),
        user_request.chars().take(30_000).collect::<String>(),
        completion.chars().take(2_000).collect::<String>(),
    );
    let output = agent_oneshot_with_model(cwd, &prompt, invocation, "a task title", true)?;
    let title = output.trim().trim_matches(['"', '\'', '`']).trim();
    let title = title.trim_end_matches('.');
    if title.is_empty() || title.contains('\n') || title.chars().count() > 80 {
        bail!(
            "{} returned an invalid task title",
            invocation.provider.display_name()
        );
    }
    Ok(title.to_owned())
}

/// Shared one-shot provider invocation for generated text — commit subjects
/// and terminal commands take the same path. `description` names what was
/// being generated in failure messages ("a commit message"). Returns the
/// provider's raw stdout; the caller normalizes it.
pub fn agent_oneshot(
    cwd: &Path,
    prompt: &str,
    invocation: &AgentInvocation,
    description: &str,
) -> anyhow::Result<String> {
    agent_oneshot_with_model(cwd, prompt, invocation, description, false)
}

/// Run an isolated text request using the caller's selected model, including
/// for providers whose commit-message path pins a separate cheap tier.
pub(crate) fn agent_oneshot_with_model(
    cwd: &Path,
    prompt: &str,
    invocation: &AgentInvocation,
    description: &str,
    use_requested_model: bool,
) -> anyhow::Result<String> {
    let amp_settings = if invocation.provider == ProviderKind::Amp {
        let path = std::env::temp_dir().join(format!("waku-amp-commit-{}.json", Uuid::new_v4()));
        fs::write(
            &path,
            r#"{"amp.tools.enable":[],"amp.notifications.enabled":false,"amp.skills.disableClaudeCodeSkills":true}"#,
        )
        .context("could not prepare Amp generation settings")?;
        Some(path)
    } else {
        None
    };
    let mut args = if use_requested_model {
        agent_arguments_with_model(
            invocation.provider,
            invocation.model.as_deref(),
            invocation.reasoning_effort.as_deref(),
            prompt,
            amp_settings.as_deref(),
            true,
        )
    } else {
        agent_arguments(
            invocation.provider,
            invocation.model.as_deref(),
            invocation.reasoning_effort.as_deref(),
            prompt,
            amp_settings.as_deref(),
        )
    };
    if invocation.provider == ProviderKind::Muse && muse_supports_no_session_log(&invocation.binary)
    {
        // Keep a commit-subject run out of the user's session history.
        args.insert(1, OsString::from("--no-session-log"));
    }
    let mut command = crate::command_env::command(&invocation.binary);
    command
        .args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("CI", "1");
    let result = run_capture(&mut command, AGENT_TIMEOUT).with_context(|| {
        format!(
            "{} could not generate {}",
            invocation.provider.display_name(),
            description
        )
    });
    if let Some(path) = amp_settings {
        let _ = fs::remove_file(path);
    }
    let output = result?;
    if !output.status.success() {
        bail!(
            "{} could not generate {}: {}",
            invocation.provider.display_name(),
            description,
            command_error(&output)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn commit(cwd: &Path, message: &str, include_unstaged: bool) -> anyhow::Result<()> {
    ensure_repository(cwd)?;
    let message = normalize_message(message).ok_or_else(|| anyhow!("enter a commit message"))?;
    if include_unstaged {
        git_success(cwd, &["add", "-A", "--", "."])?;
    }
    let staged = git_capture(cwd, &["diff", "--no-relative", "--cached", "--quiet", "--"])?;
    match staged.status.code() {
        Some(1) => {}
        Some(0) => bail!("there are no staged changes to commit"),
        _ => bail!(
            "could not inspect staged changes: {}",
            command_error(&staged)
        ),
    }
    git_success(cwd, &["commit", "-m", &message])?;
    Ok(())
}

pub fn push(cwd: &Path) -> anyhow::Result<()> {
    ensure_repository(cwd)?;
    if upstream(cwd)?.is_some() {
        git_success(cwd, &["push"])?;
        return Ok(());
    }
    let branch = git_optional_stdout(cwd, &["branch", "--show-current"])?
        .filter(|branch| !branch.is_empty())
        .ok_or_else(|| anyhow!("cannot push a detached HEAD"))?;
    let remote = remote_for_branch(cwd, &branch)?
        .ok_or_else(|| anyhow!("no Git remote is configured for this branch"))?;
    git_success(cwd, &["push", "--set-upstream", &remote, &branch])?;
    Ok(())
}

fn commit_prompt(cwd: &Path, include_unstaged: bool) -> anyhow::Result<String> {
    ensure_repository(cwd)?;
    let staged_status = git_stdout(
        cwd,
        &["diff", "--no-relative", "--cached", "--name-status", "--"],
    )?;
    let staged = git_stdout(
        cwd,
        &[
            "diff",
            "--no-relative",
            "--cached",
            "--no-ext-diff",
            "--no-color",
            "--",
        ],
    )?;
    let (status, unstaged) = if include_unstaged {
        // Match commit's `git add -A -- .`. Only the existing index spans
        // the whole checkout when the project is a subdirectory.
        (
            git_stdout(
                cwd,
                &[
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "--",
                    ".",
                ],
            )?,
            git_stdout(
                cwd,
                &[
                    "diff",
                    "--no-relative",
                    "--no-ext-diff",
                    "--no-color",
                    "--",
                    ".",
                ],
            )?,
        )
    } else {
        (staged_status, String::new())
    };
    if status.trim().is_empty() && staged.trim().is_empty() && unstaged.trim().is_empty() {
        bail!("there are no changes to describe");
    }
    let mut context = format!("Git status:\n{status}\n\nStaged diff:\n{staged}");
    if include_unstaged {
        context.push_str("\n\nUnstaged diff (will be included):\n");
        context.push_str(&unstaged);
    }
    let (context, truncated) = truncate_utf8(context, MAX_DIFF_BYTES);
    Ok(format!(
        "Generate a concise Git commit subject for the changes below.\n\
         Return exactly one line and nothing else: no quotes, Markdown, prefix, explanation, or trailing period.\n\
         Use imperative mood and at most 72 characters. Do not call tools; all context is included here.{}\n\n{}",
        if truncated {
            " The diff was truncated, so summarize only what is supported by the visible context."
        } else {
            ""
        },
        context
    ))
}

/// Whether this Muse binary's `exec` accepts `--no-session-log`. The flag is
/// new enough that older installs reject it, so `exec --help` is probed once
/// per binary and the answer cached — generation must not spam the probe.
fn muse_supports_no_session_log(binary: &Path) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(supported) = cache.lock().unwrap().get(binary) {
        return *supported;
    }
    let supported = run_capture(
        crate::command_env::command(binary).args(["exec", "--help"]),
        Duration::from_secs(10),
    )
    .map(|output| {
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--no-session-log")
    })
    .unwrap_or(false);
    cache.lock().unwrap().insert(binary.to_owned(), supported);
    supported
}

pub(crate) fn agent_arguments(
    provider: ProviderKind,
    model: Option<&str>,
    reasoning_effort: Option<&str>,
    prompt: &str,
    amp_settings: Option<&Path>,
) -> Vec<OsString> {
    agent_arguments_with_model(
        provider,
        model,
        reasoning_effort,
        prompt,
        amp_settings,
        false,
    )
}

fn agent_arguments_with_model(
    provider: ProviderKind,
    model: Option<&str>,
    reasoning_effort: Option<&str>,
    prompt: &str,
    amp_settings: Option<&Path>,
    use_requested_model: bool,
) -> Vec<OsString> {
    let mut args = Vec::<OsString>::new();
    fn push(args: &mut Vec<OsString>, value: &str) {
        args.push(OsString::from(value));
    }
    match provider {
        // `-p` takes the prompt as its own value, so it cannot trail as a
        // positional argument the way the other providers pass it.
        ProviderKind::Antigravity => {
            push(&mut args, "-p");
            push(&mut args, prompt);
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            return args;
        }
        ProviderKind::Amp => {
            push(&mut args, "--execute");
            push(&mut args, "--no-color");
            push(&mut args, "--no-ide");
            push(&mut args, "--no-notifications");
            if let Some(settings) = amp_settings {
                push(&mut args, "--settings-file");
                args.push(settings.as_os_str().to_owned());
            }
            if let Some(model) = model {
                push(&mut args, "--mode");
                push(&mut args, model);
            }
            if let Some(effort) = reasoning_effort {
                push(&mut args, "--effort");
                push(&mut args, effort);
            }
        }
        ProviderKind::Claude => {
            push(&mut args, "--print");
            push(&mut args, "--output-format");
            push(&mut args, "text");
            push(&mut args, "--permission-mode");
            push(&mut args, "plan");
            push(&mut args, "--tools");
            push(&mut args, "");
            push(&mut args, "--disable-slash-commands");
            push(&mut args, "--no-session-persistence");
            push(&mut args, "--no-chrome");
            push(&mut args, "--model");
            push(
                &mut args,
                if use_requested_model {
                    model.unwrap_or(CLAUDE_COMMIT_MODEL)
                } else {
                    CLAUDE_COMMIT_MODEL
                },
            );
            push(&mut args, "--effort");
            push(
                &mut args,
                if use_requested_model {
                    reasoning_effort.unwrap_or(CLAUDE_COMMIT_EFFORT)
                } else {
                    CLAUDE_COMMIT_EFFORT
                },
            );
        }
        ProviderKind::Codex => {
            push(&mut args, "exec");
            push(&mut args, "--sandbox");
            push(&mut args, "read-only");
            push(&mut args, "--ephemeral");
            push(&mut args, "--color");
            push(&mut args, "never");
            push(&mut args, "--skip-git-repo-check");
            push(&mut args, "--model");
            push(
                &mut args,
                if use_requested_model {
                    model.unwrap_or(CODEX_COMMIT_MODEL)
                } else {
                    CODEX_COMMIT_MODEL
                },
            );
            push(&mut args, "-c");
            push(
                &mut args,
                if use_requested_model && model.is_some_and(|model| model != CODEX_COMMIT_MODEL) {
                    r#"model_reasoning_effort="low""#
                } else {
                    CODEX_COMMIT_EFFORT
                },
            );
        }
        // Copilot's single-shot mode is `-p`; `--silent` keeps stdout to the
        // answer alone and custom instructions stay off so a repo's own
        // guidance cannot steer the commit format. The prompt forbids tools.
        ProviderKind::Copilot => {
            push(&mut args, "--silent");
            push(&mut args, "--no-custom-instructions");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            push(&mut args, "-p");
        }
        ProviderKind::Cursor => {
            push(&mut args, "--print");
            push(&mut args, "--output-format");
            push(&mut args, "text");
            push(&mut args, "--mode");
            push(&mut args, "ask");
            push(&mut args, "--sandbox");
            push(&mut args, "enabled");
            push(&mut args, "--trust");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
        }
        ProviderKind::DeepSeek => {
            // The headless profile is Harness's one-shot, stdout-only client.
            // The commit prompt embeds all context and explicitly forbids tools.
            push(&mut args, "--profile");
            push(&mut args, "headless");
        }
        // Non-interactive `--print` cannot show Devin's workspace-trust prompt,
        // so the trust check is skipped. `--print --` keeps the subject as a
        // trailing positional rather than `--print`'s optional value.
        ProviderKind::Devin => {
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            push(&mut args, "--respect-workspace-trust");
            push(&mut args, "false");
            push(&mut args, "--print");
            push(&mut args, "--");
        }
        ProviderKind::Droid => {
            // `droid exec` is the one-shot stdout client, and its default
            // read-only autonomy is exactly right for a commit message. The
            // commit prompt is what forbids tools.
            push(&mut args, "exec");
            push(&mut args, "--output-format");
            push(&mut args, "text");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
        }
        ProviderKind::Fx => {
            push(&mut args, "ask");
            push(&mut args, "--no-save");
            push(&mut args, "--no-color");
            push(&mut args, "--");
        }
        // `opencode run` takes the message positionally. `--standalone` runs
        // the one-shot on a private server instead of starting, or occupying,
        // the user's background service. Reasoning effort is the model's
        // variant, which rides on the model as `provider/model#variant`; a
        // variant without a model is an error rather than a default.
        ProviderKind::OpenCode => {
            push(&mut args, "run");
            push(&mut args, "--standalone");
            push(&mut args, "--agent");
            push(&mut args, "plan");
            if let Some(model) = model {
                push(&mut args, "--model");
                match reasoning_effort {
                    Some(effort) => push(&mut args, &format!("{model}#{effort}")),
                    None => push(&mut args, model),
                }
            }
        }
        ProviderKind::Grok => {
            push(&mut args, "--single");
            push(&mut args, prompt);
            push(&mut args, "--output-format");
            push(&mut args, "plain");
            push(&mut args, "--permission-mode");
            push(&mut args, "plan");
            push(&mut args, "--tools");
            push(&mut args, "");
            push(&mut args, "--no-memory");
            push(&mut args, "--no-subagents");
            push(&mut args, "--disable-web-search");
            push(&mut args, "--verbatim");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            if let Some(effort) = reasoning_effort {
                push(&mut args, "--reasoning-effort");
                push(&mut args, effort);
            }
            return args;
        }
        // Kimi carries the prompt as `--prompt`'s value rather than a trailing
        // positional, so it returns early. It has no tool or session switches
        // to turn off; the commit prompt is what forbids tool use.
        ProviderKind::Kimi => {
            push(&mut args, "--prompt");
            push(&mut args, prompt);
            push(&mut args, "--output-format");
            push(&mut args, "text");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            return args;
        }
        // `goose run` is the one-shot client; `--no-session` keeps the
        // commit-message run out of the user's session history, and the
        // prompt is what forbids tool use.
        ProviderKind::Goose => {
            push(&mut args, "run");
            push(&mut args, "--no-session");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            push(&mut args, "--text");
            push(&mut args, prompt);
            return args;
        }
        // `muse exec` is the one-shot client; the prompt forbids tool use.
        ProviderKind::Muse => {
            push(&mut args, "exec");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
        }
        // Oh My Pi rejects unknown flags outright, so it gets its own list
        // rather than Pi's: context files are `--no-rules`, and it has no
        // prompt-template or project-trust switch to turn off.
        ProviderKind::OhMyPi => {
            push(&mut args, "--print");
            push(&mut args, "--no-session");
            push(&mut args, "--no-tools");
            push(&mut args, "--no-rules");
            push(&mut args, "--no-extensions");
            push(&mut args, "--no-skills");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            if let Some(effort) = reasoning_effort {
                push(&mut args, "--thinking");
                push(&mut args, effort);
            }
        }
        ProviderKind::Pi => {
            push(&mut args, "--print");
            push(&mut args, "--no-session");
            push(&mut args, "--no-tools");
            push(&mut args, "--no-context-files");
            push(&mut args, "--no-extensions");
            push(&mut args, "--no-skills");
            push(&mut args, "--no-prompt-templates");
            push(&mut args, "--no-approve");
            if let Some(model) = model {
                push(&mut args, "--model");
                push(&mut args, model);
            }
            if let Some(effort) = reasoning_effort {
                push(&mut args, "--thinking");
                push(&mut args, effort);
            }
        }
    }
    push(&mut args, prompt);
    args
}

fn normalize_message(output: &str) -> Option<String> {
    let clean = strip_ansi(output);
    let mut candidates = clean
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != "```")
        .filter(|line| !line.starts_with("[tool]") && !line.starts_with("[thinking]"))
        .collect::<Vec<_>>();
    let candidate = candidates.pop()?.trim_matches('`').trim();
    let candidate = candidate
        .strip_prefix("Commit message:")
        .or_else(|| candidate.strip_prefix("Commit subject:"))
        .unwrap_or(candidate)
        .trim()
        .trim_matches(['\"', '\'', '`'])
        .trim_end_matches('.')
        .trim();
    if candidate.is_empty() {
        return None;
    }
    Some(candidate.chars().take(200).collect())
}

pub(crate) fn truncate_utf8(mut value: String, limit: usize) -> (String, bool) {
    if value.len() <= limit {
        return (value, false);
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    value.push_str("\n\n[diff truncated]");
    (value, true)
}

pub fn ensure_repository(cwd: &Path) -> anyhow::Result<()> {
    git_success(cwd, &["rev-parse", "--git-dir"]).map(|_| ())
}

fn status_flags(status: &str) -> (bool, bool) {
    status
        .lines()
        .fold((false, false), |(staged, unstaged), line| {
            let bytes = line.as_bytes();
            if bytes.len() < 2 {
                return (staged, unstaged);
            }
            let x = bytes[0];
            let y = bytes[1];
            (
                staged || (x != b' ' && x != b'?'),
                unstaged || y != b' ' || x == b'?',
            )
        })
}

fn combined_numstat(cwd: &Path, has_staged: bool) -> anyhow::Result<(u64, u64)> {
    // git add -A -- . replaces only the project's part of the index. Compare
    // that part directly to HEAD so edits that undo a staged change cancel out.
    let project_diff = |base: &str| {
        numstat(
            cwd,
            &["diff", "--no-relative", "--numstat", base, "--", "."],
        )
    };
    let project = project_diff("HEAD").or_else(|error| {
        if git_optional_stdout(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"])?.is_some() {
            return Err(error);
        }
        project_diff(crate::checkpoint::EMPTY_TREE)
    })?;
    if !has_staged {
        return Ok(project);
    }
    let outside = numstat(
        cwd,
        &[
            "diff",
            "--no-relative",
            "--cached",
            "--numstat",
            "--",
            ":(exclude).",
        ],
    )?;
    Ok((project.0 + outside.0, project.1 + outside.1))
}

fn numstat(cwd: &Path, args: &[&str]) -> anyhow::Result<(u64, u64)> {
    let output = git_stdout(cwd, args)?;
    Ok(output.lines().fold((0, 0), |(additions, deletions), line| {
        let mut fields = line.splitn(3, '\t');
        let added = fields.next().and_then(|value| value.parse::<u64>().ok());
        let deleted = fields.next().and_then(|value| value.parse::<u64>().ok());
        match (added, deleted) {
            (Some(added), Some(deleted)) => (additions + added, deletions + deleted),
            _ => (additions, deletions),
        }
    }))
}

pub(crate) fn upstream(cwd: &Path) -> anyhow::Result<Option<String>> {
    git_optional_stdout(
        cwd,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
}

pub(crate) fn remote_for_branch(cwd: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    let remotes = git_stdout(cwd, &["remote"])?;
    let mut remotes = remotes.lines().filter(|remote| !remote.is_empty());
    if remotes.clone().any(|remote| remote == "origin") {
        return Ok(Some("origin".to_owned()));
    }
    let _ = branch;
    Ok(remotes.next().map(str::to_owned))
}

pub(crate) fn push_target(cwd: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    if let Some(upstream) = upstream(cwd)? {
        return Ok(Some(upstream));
    }
    let Some(remote) = remote_for_branch(cwd, branch)? else {
        return Ok(None);
    };
    let target = format!("{remote}/{branch}");
    let exists = git_capture(
        cwd,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{target}"),
        ],
    )?;
    Ok(exists.status.success().then_some(target))
}

pub fn git_stdout(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = git_capture_exact(cwd, args)?;
    if !output.status.success() {
        bail!("Git command failed: {}", command_error(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

pub fn git_optional_stdout(cwd: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    let output = git_capture_exact(cwd, args)?;
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ));
    }
    if output.status.code() == Some(1) || output.status.code() == Some(128) {
        return Ok(None);
    }
    bail!("Git command failed: {}", command_error(&output))
}

pub fn git_success(cwd: &Path, args: &[&str]) -> anyhow::Result<CapturedOutput> {
    let output = git_capture(cwd, args)?;
    if output.status.success() {
        Ok(output)
    } else {
        bail!("Git command failed: {}", command_error(&output))
    }
}

/// Status/diagnostic output for mutations and exit-code probes. Verbose
/// diagnostics never stop a mutation before its ordinary completion.
pub fn git_capture(cwd: &Path, args: &[&str]) -> anyhow::Result<CapturedOutput> {
    capture_git(
        cwd,
        args,
        waku_exec::capture::OutputLimit::Prefix(MAX_STDOUT_BYTES),
        GIT_TIMEOUT,
    )
}

pub(crate) fn git_capture_exact(cwd: &Path, args: &[&str]) -> anyhow::Result<CapturedOutput> {
    capture_git(
        cwd,
        args,
        waku_exec::capture::OutputLimit::Exact(crate::process::MAX_METADATA_BYTES),
        crate::process::READ_TIMEOUT,
    )
}

fn capture_git(
    cwd: &Path,
    args: &[&str],
    stdout: waku_exec::capture::OutputLimit,
    timeout: Duration,
) -> anyhow::Result<CapturedOutput> {
    let mut command = crate::command_env::search_path_command("git");
    command.args(args).current_dir(cwd);
    if matches!(stdout, waku_exec::capture::OutputLimit::Exact(_)) {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let limit = Instant::now() + timeout;
    let deadline =
        GIT_DEADLINE.with(|deadline| deadline.get().map_or(limit, |parent| parent.min(limit)));
    let output = crate::process::output(&mut command, deadline, stdout, None)?;
    Ok(CapturedOutput {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

pub(crate) fn run_capture(
    command: &mut crate::command_env::Proc,
    timeout: Duration,
) -> anyhow::Result<CapturedOutput> {
    run_capture_inner(
        command,
        timeout,
        None,
        waku_exec::capture::OutputLimit::Prefix(MAX_STDOUT_BYTES),
    )
}

fn run_capture_inner(
    command: &mut crate::command_env::Proc,
    timeout: Duration,
    input: Option<&[u8]>,
    stdout: waku_exec::capture::OutputLimit,
) -> anyhow::Result<CapturedOutput> {
    let options = waku_exec::capture::CaptureOptions {
        deadline: Instant::now() + timeout,
        stdout,
        stderr: waku_exec::capture::OutputLimit::Prefix(MAX_STDERR_BYTES),
    };
    let mut output = match waku_exec::capture::capture(command, options, input) {
        Ok(output) => output,
        Err(waku_exec::capture::CaptureError::Deadline) => {
            return Err(ProcessTimedOut(timeout).into());
        }
        Err(error) => return Err(error.into()),
    };
    if output.stdout_truncated {
        output
            .stdout
            .extend_from_slice(b"\n[diagnostic output truncated]\n");
    }
    if output.stderr_truncated {
        output
            .stderr
            .extend_from_slice(b"\n[diagnostic output truncated]\n");
    }
    Ok(CapturedOutput {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

pub fn command_error(output: &CapturedOutput) -> String {
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    let stderr = stderr.trim();
    if stderr.is_empty() {
        format!("process exited with {}", output.status)
    } else {
        let mut displayed = stderr.chars().take(MAX_ERROR_CHARS).collect::<String>();
        if displayed.len() < stderr.len() {
            displayed.push_str("\n…output truncated");
        }
        displayed
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    fn run_git(cwd: &Path, args: &[&str]) {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository() -> PathBuf {
        let root = std::env::temp_dir().join(format!("waku-commit-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        run_git(&root, &["init", "-b", "main"]);
        run_git(&root, &["config", "user.name", "Goddard Tests"]);
        run_git(&root, &["config", "user.email", "waku@example.com"]);
        fs::write(root.join("README.md"), "one\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-m", "initial"]);
        root
    }

    #[test]
    fn checkout_status_reports_dirt_and_unpushed_commits() {
        let root = repository();
        let status = checkout_status(&root, None).unwrap().unwrap();
        assert!(!status.uncommitted_changes);
        // No remote configured: nothing can be pushed, so no count.
        assert_eq!(status.unpushed_commits, 0);

        fs::write(root.join("new.txt"), "untracked\n").unwrap();
        assert!(
            checkout_status(&root, None)
                .unwrap()
                .unwrap()
                .uncommitted_changes
        );

        run_git(
            &root,
            &["remote", "add", "origin", "https://example.com/repo.git"],
        );
        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-m", "second"]);
        let status = checkout_status(&root, None).unwrap().unwrap();
        assert!(!status.uncommitted_changes);
        assert_eq!(status.unpushed_commits, 1);
    }

    #[test]
    fn archive_preview_lists_dirty_files_and_unpushed_subjects() {
        let root = repository();
        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert!(preview.files.is_empty());
        assert!(preview.unpushed_commits.is_empty());

        fs::write(root.join("README.md"), "edited\n").unwrap();
        fs::write(root.join("new.txt"), "untracked\n").unwrap();
        run_git(
            &root,
            &["remote", "add", "origin", "https://example.com/repo.git"],
        );
        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run_git(&root, &["add", "new.txt"]);
        run_git(&root, &["commit", "-m", "add new.txt"]);
        fs::write(root.join("scratch.txt"), "scratch\n").unwrap();

        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert!(
            preview
                .files
                .iter()
                .any(|file| file.path == "README.md" && file.status == "M"),
            "{:?}",
            preview.files
        );
        assert!(
            preview
                .files
                .iter()
                .any(|file| file.path == "scratch.txt" && file.status == "??"),
            "{:?}",
            preview.files
        );
        assert_eq!(preview.unpushed_commits, ["add new.txt"]);

        let eligibility = archive_eligibility(&root, None).unwrap().unwrap();
        assert_eq!(eligibility.files.len(), 1);
        assert!(eligibility.unpushed_commits.is_empty());

        fs::remove_file(root.join("scratch.txt")).unwrap();
        run_git(&root, &["restore", "README.md"]);
        let eligibility = archive_eligibility(&root, None).unwrap().unwrap();
        assert!(eligibility.files.is_empty());
        assert_eq!(eligibility.unpushed_commits, ["add new.txt"]);

        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let eligibility = archive_eligibility(&root, None).unwrap().unwrap();
        assert!(eligibility.files.is_empty());
        assert!(eligibility.unpushed_commits.is_empty());

        fs::create_dir(root.join("scratch")).unwrap();
        fs::write(root.join("scratch").join("nested.txt"), "untracked\n").unwrap();
        let eligibility = archive_eligibility(&root, None).unwrap().unwrap();
        assert_eq!(eligibility.files.len(), 1);
        assert_eq!(eligibility.files[0].status, "??");
    }

    #[test]
    fn commits_merged_into_another_branch_are_not_unpushed() {
        let root = repository();
        run_git(
            &root,
            &["remote", "add", "origin", "https://example.com/repo.git"],
        );
        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run_git(&root, &["checkout", "-b", "session-branch"]);
        run_git(&root, &["commit", "--allow-empty", "-m", "session work"]);

        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert_eq!(preview.unpushed_commits, ["session work"]);
        assert_eq!(
            checkout_status(&root, None)
                .unwrap()
                .unwrap()
                .unpushed_commits,
            1
        );

        run_git(&root, &["checkout", "main"]);
        run_git(
            &root,
            &["merge", "--no-ff", "-m", "merge session", "session-branch"],
        );
        run_git(&root, &["checkout", "session-branch"]);

        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert!(preview.unpushed_commits.is_empty());
        assert_eq!(
            checkout_status(&root, None)
                .unwrap()
                .unwrap()
                .unpushed_commits,
            0
        );

        run_git(&root, &["checkout", "--detach", "HEAD"]);
        assert!(
            archive_preview(&root, None)
                .unwrap()
                .unwrap()
                .unpushed_commits
                .is_empty()
        );
    }

    #[test]
    fn a_rebased_base_does_not_list_its_rewritten_commits() {
        let root = repository();
        run_git(
            &root,
            &["remote", "add", "origin", "https://example.com/repo.git"],
        );
        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run_git(&root, &["checkout", "-b", "dev"]);
        fs::write(root.join("a.txt"), "a\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-m", "base one"]);
        fs::write(root.join("b.txt"), "b\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-m", "base two"]);
        run_git(&root, &["checkout", "-b", "session-branch"]);
        run_git(&root, &["commit", "--allow-empty", "-m", "session work"]);

        // Rewrite the base the way a rebase leaves it: same patches, new
        // SHAs. The checkout still carries the old chain, so reachability
        // alone reports it as unpushed.
        run_git(&root, &["checkout", "dev"]);
        run_git(&root, &["commit", "--amend", "-m", "base two (rebased)"]);
        run_git(&root, &["checkout", "session-branch"]);

        // A base that never received the patches keeps the warning.
        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert_eq!(preview.unpushed_commits, ["session work", "base two"]);

        let preview = archive_preview(&root, Some("dev")).unwrap().unwrap();
        assert_eq!(preview.unpushed_commits, ["session work"]);
        assert_eq!(
            checkout_status(&root, Some("dev"))
                .unwrap()
                .unwrap()
                .unpushed_commits,
            1
        );
    }

    #[test]
    fn archive_preview_is_none_outside_a_repository() {
        let root = std::env::temp_dir().join(format!("waku-preview-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        assert!(archive_preview(&root, None).unwrap().is_none());
    }

    #[test]
    fn archive_preview_tolerates_deleted_paths_but_preserves_file_deletions() {
        let root = repository();
        fs::remove_file(root.join("README.md")).unwrap();
        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert!(
            preview
                .files
                .iter()
                .any(|file| file.path == "README.md" && file.status == "D")
        );

        fs::remove_dir_all(&root).unwrap();
        let preview = archive_preview(&root, None).unwrap().unwrap();
        assert!(preview.files.is_empty());
        assert!(preview.unpushed_commits.is_empty());
    }

    #[test]
    fn checkout_status_is_none_outside_a_repository() {
        let root = std::env::temp_dir().join(format!("waku-status-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        assert!(checkout_status(&root, None).unwrap().is_none());
    }

    #[test]
    fn checkout_status_distinguishes_removed_paths_from_broken_git_metadata() {
        let root = std::env::temp_dir().join(format!("waku-status-failure-{}", Uuid::new_v4()));
        assert!(checkout_status(&root, None).unwrap().is_none());
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".git"), "gitdir: missing-admin-directory\n").unwrap();
        assert!(checkout_status(&root, None).is_err());
        fs::remove_file(root.join(".git")).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        assert!(checkout_status(&root, None).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inspect_and_commit_include_unstaged_changes() {
        let root = repository();
        fs::write(root.join("README.md"), "one\ntwo\n").unwrap();
        let snapshot = inspect(&root).unwrap();
        assert_eq!(snapshot.branch, "main");
        assert!(snapshot.has_unstaged);
        assert_eq!(snapshot.additions, 1);

        commit(&root, "Update readme", true).unwrap();
        assert!(!inspect(&root).unwrap().has_unstaged);
        assert_eq!(
            git_stdout(&root, &["log", "-1", "--pretty=%s"]).unwrap(),
            "Update readme"
        );
    }

    #[test]
    fn first_commit_counts_the_latest_contents_of_a_staged_file() {
        let root = repository();
        run_git(&root, &["switch", "--orphan", "first"]);
        fs::write(root.join("file"), "first\nsecond\n").unwrap();
        run_git(&root, &["add", "file"]);
        fs::write(root.join("file"), "replacement\n").unwrap();
        let snapshot = inspect(&root).unwrap();
        assert_eq!(snapshot.staged_additions, 2);
        assert_eq!((snapshot.additions, snapshot.deletions), (1, 0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_commit_counts_only_project_edits_and_the_outside_index() {
        let root = repository();
        let nested = root.join("src");
        fs::create_dir(&nested).unwrap();
        fs::write(root.join("README.md"), "one\nstaged\n").unwrap();
        fs::write(nested.join("file"), "first\nsecond\n").unwrap();
        run_git(&root, &["add", "."]);
        fs::write(root.join("README.md"), "unrelated\n").unwrap();
        fs::write(nested.join("file"), "replacement\n").unwrap();
        for relative in ["true", "false"] {
            run_git(&root, &["config", "diff.relative", relative]);
            let snapshot = inspect(&nested).unwrap();
            assert_eq!(
                (snapshot.staged_additions, snapshot.staged_deletions),
                (3, 0)
            );
            assert_eq!((snapshot.additions, snapshot.deletions), (2, 0));
            let whole = inspect(&root).unwrap();
            assert_eq!((whole.additions, whole.deletions), (2, 1));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staged_only_commit_from_subfolder_sees_all_index_entries() {
        let root = repository();
        let nested = root.join("src");
        fs::create_dir(&nested).unwrap();
        run_git(&root, &["config", "diff.relative", "true"]);
        fs::write(root.join("README.md"), "staged outside\n").unwrap();
        run_git(&root, &["add", "README.md"]);
        fs::write(root.join("README.md"), "later edit\n").unwrap();
        assert_eq!(inspect(&nested).unwrap().staged_additions, 1);
        let prompt = commit_prompt(&nested, false).unwrap();
        assert!(prompt.contains("+staged outside"));
        assert!(!prompt.contains("later edit"));
        commit(&nested, "Nested staged commit", false).unwrap();
        assert_eq!(
            git_stdout(&root, &["show", "HEAD:README.md"]).unwrap(),
            "staged outside"
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "later edit\n"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staged_only_commit_leaves_later_worktree_edit() {
        let root = repository();
        fs::write(root.join("README.md"), "one\ntwo\n").unwrap();
        run_git(&root, &["add", "README.md"]);
        fs::write(root.join("README.md"), "one\ntwo\nthree\n").unwrap();

        commit(&root, "Stage one change", false).unwrap();
        let snapshot = inspect(&root).unwrap();
        assert!(!snapshot.has_staged);
        assert!(snapshot.has_unstaged);
    }

    #[test]
    fn nested_prompt_only_describes_edits_that_commit_will_include() {
        let root = repository();
        let nested = root.join("src");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("lib.rs"), "initial\n").unwrap();
        run_git(&root, &["add", "src"]);
        run_git(&root, &["commit", "-m", "Add project"]);
        fs::write(root.join("README.md"), "outside staged\n").unwrap();
        run_git(&root, &["add", "README.md"]);
        fs::write(root.join("README.md"), "outside unstaged\n").unwrap();
        fs::write(root.join("outside.txt"), "untracked\n").unwrap();
        fs::write(nested.join("lib.rs"), "inside edit\n").unwrap();
        fs::write(nested.join("inside.txt"), "untracked\n").unwrap();

        for relative in ["false", "true"] {
            run_git(&root, &["config", "diff.relative", relative]);
            let prompt = commit_prompt(&nested, true).unwrap();
            assert!(prompt.contains("+outside staged"));
            assert!(prompt.contains("+inside edit"));
            assert!(prompt.contains("inside.txt"));
            assert!(!prompt.contains("outside unstaged"));
            assert!(!prompt.contains("outside.txt"));
        }
        commit(&nested, "Include project edits", true).unwrap();
        assert_eq!(
            git_stdout(&root, &["show", "HEAD:README.md"]).unwrap(),
            "outside staged"
        );
        assert_eq!(
            git_stdout(&root, &["status", "--porcelain"])
                .unwrap()
                .trim(),
            "M README.md\n?? outside.txt"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staged_only_prompt_excludes_unstaged_edits() {
        let root = repository();
        fs::write(root.join("README.md"), "one\nstaged line\n").unwrap();
        run_git(&root, &["add", "README.md"]);
        fs::write(root.join("README.md"), "one\nstaged line\nunstaged line\n").unwrap();

        let staged_prompt = commit_prompt(&root, false).unwrap();
        assert!(staged_prompt.contains("staged line"));
        assert!(!staged_prompt.contains("unstaged line"));
        let all_prompt = commit_prompt(&root, true).unwrap();
        assert!(all_prompt.contains("unstaged line"));
    }
}

#[cfg(test)]
mod logic_tests {
    use super::*;

    #[test]
    fn normalizes_plain_or_wrapped_agent_output() {
        assert_eq!(
            normalize_message("\u{1b}[32m`Fix task UI.`\u{1b}[0m\n").as_deref(),
            Some("Fix task UI")
        );
        assert_eq!(
            normalize_message("Commit message: Add commit dialog\n").as_deref(),
            Some("Add commit dialog")
        );
    }

    fn has(args: &[OsString], value: &str) -> bool {
        args.iter().any(|arg| arg == value)
    }

    fn has_pair(args: &[OsString], first: &str, second: &str) -> bool {
        args.windows(2)
            .any(|pair| pair[0] == first && pair[1] == second)
    }

    #[test]
    fn every_provider_uses_a_noninteractive_generation_mode() {
        let prompt = "Generate subject";
        for provider in ProviderKind::ALL {
            let args = agent_arguments(
                provider,
                Some("model"),
                Some("low"),
                prompt,
                Some(Path::new("/tmp/amp.json")),
            );
            assert!(has(&args, prompt));
            match provider {
                ProviderKind::Antigravity => {
                    assert!(has_pair(&args, "-p", prompt));
                    assert!(has_pair(&args, "--model", "model"));
                }
                ProviderKind::Amp => {
                    assert!(has(&args, "--execute"));
                    assert!(has_pair(&args, "--settings-file", "/tmp/amp.json"));
                    assert!(has_pair(&args, "--mode", "model"));
                    assert!(has_pair(&args, "--effort", "low"));
                }
                ProviderKind::Codex => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("exec"));
                    assert!(has_pair(&args, "--sandbox", "read-only"));
                    assert!(has(&args, "--ephemeral"));
                    assert!(has(&args, "--skip-git-repo-check"));
                }
                ProviderKind::OpenCode => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("run"));
                    assert!(has(&args, "--standalone"));
                    assert!(has_pair(&args, "--agent", "plan"));
                    assert!(has_pair(&args, "--model", "model#low"));
                }
                ProviderKind::Claude => {
                    assert!(has(&args, "--print"));
                    assert!(has_pair(&args, "--permission-mode", "plan"));
                    assert!(has_pair(&args, "--tools", ""));
                    assert!(has(&args, "--no-session-persistence"));
                }
                ProviderKind::Copilot => {
                    assert!(has(&args, "--silent"));
                    assert!(has(&args, "--no-custom-instructions"));
                    assert!(has_pair(&args, "-p", prompt));
                    assert!(has_pair(&args, "--model", "model"));
                }
                ProviderKind::Cursor => {
                    assert!(has(&args, "--print"));
                    assert!(has_pair(&args, "--mode", "ask"));
                    assert!(has_pair(&args, "--sandbox", "enabled"));
                }
                ProviderKind::DeepSeek => {
                    assert!(has_pair(&args, "--profile", "headless"));
                }
                ProviderKind::Devin => {
                    assert!(has_pair(&args, "--respect-workspace-trust", "false"));
                    assert!(has(&args, "--print"));
                    assert!(has(&args, "--"));
                    assert!(has_pair(&args, "--model", "model"));
                }
                ProviderKind::Droid => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("exec"));
                    assert!(has_pair(&args, "--output-format", "text"));
                    assert!(has_pair(&args, "--model", "model"));
                }
                ProviderKind::Fx => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("ask"));
                    assert!(has(&args, "--no-save"));
                    assert!(has(&args, "--no-color"));
                    assert!(has(&args, "--"));
                }
                ProviderKind::Goose => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("run"));
                    assert!(has(&args, "--no-session"));
                    assert!(has_pair(&args, "--model", "model"));
                    assert!(has_pair(&args, "--text", prompt));
                }
                ProviderKind::Grok => {
                    assert!(has_pair(&args, "--single", prompt));
                    assert!(has_pair(&args, "--permission-mode", "plan"));
                    assert!(has_pair(&args, "--tools", ""));
                    assert!(has(&args, "--no-memory"));
                    assert!(has(&args, "--no-subagents"));
                    assert!(has_pair(&args, "--reasoning-effort", "low"));
                }
                ProviderKind::Pi => {
                    assert!(has(&args, "--print"));
                    assert!(has(&args, "--no-session"));
                    assert!(has(&args, "--no-tools"));
                    assert!(has_pair(&args, "--thinking", "low"));
                }
                ProviderKind::OhMyPi => {
                    assert!(has(&args, "--print"));
                    assert!(has(&args, "--no-session"));
                    assert!(has(&args, "--no-tools"));
                    assert!(has(&args, "--no-rules"));
                    assert!(has_pair(&args, "--thinking", "low"));
                }
                ProviderKind::Kimi => {
                    assert!(has_pair(&args, "--prompt", prompt));
                    assert!(has_pair(&args, "--output-format", "text"));
                    assert!(has_pair(&args, "--model", "model"));
                }
                ProviderKind::Muse => {
                    assert_eq!(args.first().and_then(|arg| arg.to_str()), Some("exec"));
                    assert!(has_pair(&args, "--model", "model"));
                }
            }
        }
    }

    /// The session's own model must not reach commit-message generation for the
    /// two providers that name a cheap tier: a subject line is the same job on
    /// Haiku as on Opus, and the diff is already in the prompt.
    #[test]
    fn claude_and_codex_generate_on_a_pinned_cheap_tier() {
        let claude = agent_arguments(
            ProviderKind::Claude,
            Some("claude-opus-5"),
            Some("xhigh"),
            "Generate subject",
            None,
        );
        assert!(has_pair(&claude, "--model", CLAUDE_COMMIT_MODEL));
        assert!(has_pair(&claude, "--effort", CLAUDE_COMMIT_EFFORT));
        assert!(!has(&claude, "claude-opus-5"));
        assert!(!has(&claude, "xhigh"));

        let codex = agent_arguments(
            ProviderKind::Codex,
            Some("gpt-5.6-sol"),
            Some("high"),
            "Generate subject",
            None,
        );
        assert!(has_pair(&codex, "--model", CODEX_COMMIT_MODEL));
        assert!(has_pair(&codex, "-c", CODEX_COMMIT_EFFORT));
        assert!(!has(&codex, "gpt-5.6-sol"));
        assert!(!has(&codex, "high"));
    }

    #[test]
    fn title_generation_uses_the_selected_provider_model() {
        for provider in [ProviderKind::Claude, ProviderKind::Codex] {
            let args = agent_arguments_with_model(
                provider,
                Some("my-inexpensive-model"),
                None,
                "Write title",
                None,
                true,
            );
            assert!(has_pair(&args, "--model", "my-inexpensive-model"));
        }
    }
}
