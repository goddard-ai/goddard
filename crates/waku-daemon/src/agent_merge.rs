//! Serialized submission of an employee's daemon-managed worktree to QA.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, bail};
use waku_protocol::landing::MergeSubmitBackupOutcome;

#[cfg(test)]
pub(crate) fn submit(
    project: &Path,
    source: &Path,
    recorded_base: Option<&str>,
    branch: &str,
) -> anyhow::Result<String> {
    submit_for_owner(
        project,
        source,
        recorded_base,
        branch,
        true,
        None,
        |_, _| Ok(None),
    )
    .map(|(sha, _, _)| sha)
}

pub(crate) fn submit_for_owner(
    project: &Path,
    source: &Path,
    recorded_base: Option<&str>,
    branch: &str,
    use_default: bool,
    owner: Option<uuid::Uuid>,
    finish: impl FnOnce(&str, bool) -> anyhow::Result<Option<MergeSubmitBackupOutcome>> + Send + 'static,
) -> anyhow::Result<(String, Option<MergeSubmitBackupOutcome>, Option<String>)> {
    let project = project.to_path_buf();
    let source_path = source.to_path_buf();
    let base = recorded_base.map(str::to_owned);
    let target = branch.to_owned();
    let job = waku_git::landing_queue::enqueue(
        source,
        uuid::Uuid::new_v4(),
        owner,
        waku_protocol::landing::LandingKind::Submit,
        Some(branch),
        waku_protocol::git::PullStrategy::Rebase,
        move |permit| {
            permit.check_repository(&project)?;
            let qa = waku_vcs::qa_checks::configured(&project)?;
            if let Some(b) = &qa {
                anyhow::ensure!(b.pending == target, "Pending branch changed");
                b.fetch_notes(&project)?;
            }
            let (sha, landed, cleanup_warning) = submit_inner(
                &project,
                &source_path,
                base.as_deref(),
                &target,
                use_default,
                qa.as_ref(),
            )?;
            if let Some(b) = qa {
                if landed {
                    waku_vcs::qa_checks::clear(&source_path)?;
                }
                b.publish(&project)?;
            }
            let backup = finish(&sha, landed)?;
            Ok(waku_protocol::landing::LandingResult::Submitted {
                sha,
                backup,
                cleanup_warning,
            })
        },
    )?;
    match waku_git::landing_queue::wait(job.id)? {
        waku_protocol::landing::LandingResult::Submitted {
            sha,
            backup,
            cleanup_warning,
        } => Ok((sha, backup, cleanup_warning)),
        waku_protocol::landing::LandingResult::Failed { message } => bail!("{message}"),
        _ => bail!("unexpected submission result"),
    }
}

fn submit_inner(
    project: &Path,
    source: &Path,
    recorded_base: Option<&str>,
    branch: &str,
    use_default: bool,
    batch: Option<&waku_vcs::qa_checks::Branches>,
) -> anyhow::Result<(String, bool, Option<String>)> {
    let root = git_text(project, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root.trim());
    clean(source)?;
    no_operation(source)?;
    // A submitting worktree attached to the QA branch would drive it
    // directly — its rebase and commit move the branch without any landing
    // checkout — so it must submit from a detached head like everyone else.
    let source_branch = git_text(source, &["branch", "--show-current"])?;
    if source_branch.trim() == branch {
        bail!(
            "the submitting worktree is itself checked out on the QA branch {branch:?}; detach it before submitting"
        );
    }
    let source_head = git_text(source, &["rev-parse", "--verify", "HEAD"])?;
    let source_head = source_head.trim().to_owned();
    let (local_head, bootstrap) = submission_base(&root, branch, use_default && batch.is_none())?;
    let local = local_head.trim();
    if is_ancestor(source, &source_head, local)? {
        bootstrap.create_if_needed(&root, local)?;
        return Ok((local.to_owned(), false, None));
    }

    let dev_worktrees = find_branch_worktrees(&root, branch)?;
    let existing = match dev_worktrees.as_slice() {
        [] => None,
        [worktree] => Some(worktree),
        _ => {
            // Two checkouts on the QA branch means the first `worktree list`
            // match is arbitrary — landings fast-forward whichever Git happens
            // to name and strand the other's index at an older tip, where its
            // staged state becomes a revert of everything landed since. Fail
            // closed rather than pick one.
            bail!(
                "the QA branch {branch:?} is checked out in multiple worktrees; \
             reconcile it to a single landing checkout before submitting:\n{}",
                dev_worktrees
                    .iter()
                    .map(|worktree| worktree.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    };
    // Unrelated untracked files do not prevent a fast-forward. Git itself
    // rejects any that would be overwritten, preserving the landing checkout.
    if let Some(worktree) = existing {
        clean_status(worktree, "no", "QA landing checkout")?;
        no_operation(worktree)?;
    }
    let (target, merge_checkout) = if let Some(b) = batch {
        (b.submission_base(source, local)?, None)
    } else if matches!(bootstrap, DevBootstrap::Existing) {
        sync_target(source, branch, local)?
    } else {
        (local.to_owned(), None)
    };
    let rebased_head = if is_ancestor(source, &source_head, &target)? {
        git_success(source, &["merge", "--ff-only", &target])?;
        target.clone()
    } else {
        prepare_unit(source, recorded_base, &source_head, &target)?
    };
    if rebased_head == local {
        bootstrap.create_if_needed(&root, local)?;
        return Ok((target, false, None));
    }
    // Include integration conflict resolutions in the verified change.
    verify(source, local, &rebased_head)?;
    if git_text(source, &["rev-parse", "--verify", "HEAD"])?.trim() != rebased_head {
        bail!("the submitting worktree changed during verification; QA branch was not advanced");
    }
    clean(source).context("the submitting worktree changed during verification")?;
    no_operation(source)?;
    bootstrap.create_if_needed(&root, local)?;
    if let Some(b) = batch
        && rebased_head != target
    {
        waku_vcs::qa_checks::attach(source, b, &target, &rebased_head)?;
    }
    let cleanup_warning = if let Some(worktree) = existing {
        fast_forward_checkout(worktree, branch, local, &rebased_head)?;
        check_checkout_ref(worktree, branch, &rebased_head)?;
        None
    } else {
        let created = waku_git::worktree::create_on_branch(&root, branch)
            .with_context(|| format!("could not create a QA checkout for {branch:?}"))?;
        let result = check_temporary_target(&root, &created.path, branch, local)
            .and_then(|()| fast_forward_checkout(&created.path, branch, local, &rebased_head));
        let expected_head = if result.is_ok() {
            check_checkout_ref(&created.path, branch, &rebased_head).with_context(|| {
                format!(
                    "preserved temporary QA checkout at {}",
                    created.path.display()
                )
            })?;
            &rebased_head
        } else {
            local
        };
        let warning = check_temporary_target(&root, &created.path, branch, expected_head)
            .and_then(|()| waku_git::worktree::remove(&created.path, false))
            .err()
            .map(|error| {
                format!(
                    "Preserved temporary QA checkout at {}: {error:#}",
                    created.path.display()
                )
            });
        if let Some(warning) = &warning {
            eprintln!("{warning}");
        }
        if let Err(error) = result {
            if let Some(warning) = warning {
                bail!("{error:#}\n{warning}");
            }
            return Err(error);
        }
        warning
    };
    if let Some(path) = merge_checkout.as_deref() {
        // Never force removal of a checkout the agent may have edited.
        let _ = git_status(source, &["worktree", "remove", path]);
    }
    let landed = rebased_head != target;
    Ok((rebased_head, landed, cleanup_warning))
}

fn fast_forward_checkout(
    dev_worktree: &Path,
    branch: &str,
    local: &str,
    rebased_head: &str,
) -> anyhow::Result<()> {
    clean_status(dev_worktree, "no", "QA landing checkout")?;
    no_operation(dev_worktree)?;
    check_checkout_ref(dev_worktree, branch, local).context(
        "the QA checkout changed during submission; nothing was landed, retry merge submit",
    )?;
    let merge = git_status(dev_worktree, &["merge", "--ff-only", rebased_head])?;
    if !merge.status.success() {
        bail!(
            "could not fast-forward the QA landing checkout at {}: {}",
            dev_worktree.display(),
            command_error(&merge)
        );
    }
    Ok(())
}

fn check_checkout_ref(path: &Path, branch: &str, head: &str) -> anyhow::Result<()> {
    let actual_branch = git_text(path, &["branch", "--show-current"])?;
    let actual_head = git_text(path, &["rev-parse", "--verify", "HEAD"])?;
    anyhow::ensure!(
        actual_branch.trim() == branch && actual_head.trim() == head,
        "QA checkout {} has unexpected branch {:?} or HEAD {} (expected {branch:?} at {head})",
        path.display(),
        actual_branch.trim(),
        actual_head.trim()
    );
    Ok(())
}

fn check_temporary_target(
    project: &Path,
    path: &Path,
    branch: &str,
    head: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        waku_git::worktree::is_worktree_of(project, path),
        "checkout is no longer linked to the project"
    );
    check_checkout_ref(path, branch, head)?;
    no_operation(path)?;
    let status = git_text(
        path,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
        ],
    )?;
    anyhow::ensure!(status.is_empty(), "checkout has local files or changes");
    Ok(())
}

enum DevBootstrap {
    Existing,
    FromMain,
    TrackOrigin,
}

impl DevBootstrap {
    // Create only after verification or if the work was already integrated.
    // Plain git branch refuses to overwrite a concurrently created dev.
    fn create_if_needed(&self, root: &Path, base: &str) -> anyhow::Result<()> {
        let (start, tracking) = match self {
            Self::Existing => return Ok(()),
            Self::FromMain => ("refs/heads/main", "--no-track"),
            Self::TrackOrigin => ("refs/remotes/origin/dev", "--track"),
        };
        anyhow::ensure!(
            git_text(root, &["rev-parse", "--verify", start])?.trim() == base,
            "{start} changed during submission; retry merge submit"
        );
        if matches!(self, Self::TrackOrigin) {
            // Git requires a persistent mapping to set an upstream. Extend
            // a standard single-branch clone, leaving custom mappings alone.
            let fetch = git_text(root, &["config", "--get-all", "remote.origin.fetch"])?;
            if let Some((name, dest)) = fetch
                .trim()
                .strip_prefix("+refs/heads/")
                .and_then(|spec| spec.split_once(':'))
                && !name.contains('*')
                && name != "dev"
                && dest == format!("refs/remotes/origin/{name}")
            {
                git_success(root, &["remote", "set-branches", "--add", "origin", "dev"])?;
            }
        }
        git_success(root, &["branch", tracking, "dev", start])
    }
}

fn submission_base(
    root: &Path,
    branch: &str,
    use_default: bool,
) -> anyhow::Result<(String, DevBootstrap)> {
    let local = git_capture(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    if local.status.success() {
        return Ok((String::from_utf8(local.stdout)?, DevBootstrap::Existing));
    }
    anyhow::ensure!(
        use_default && branch == "dev",
        "QA branch {branch:?} must exist locally before submitting"
    );

    // A fresh clone or single-branch fetch may not have origin/dev cached.
    if git_text(root, &["remote"])?
        .lines()
        .any(|remote| remote == "origin")
    {
        let probe = Command::new("git")
            .current_dir(root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "ls-remote",
                "--exit-code",
                "--heads",
                "origin",
                "refs/heads/dev",
            ])
            .output()
            .context("could not check origin for dev")?;
        match probe.status.code() {
            Some(0) => {
                fetch_branch(
                    root,
                    "origin",
                    "refs/heads/dev",
                    "refs/remotes/origin/dev",
                    "dev",
                )?;
                let tip = git_text(root, &["rev-parse", "--verify", "refs/remotes/origin/dev"])?;
                return Ok((tip, DevBootstrap::TrackOrigin));
            }
            Some(2) => {} // No matching remote ref.
            _ => {
                bail!("could not check origin for dev; check remote access and retry merge submit")
            }
        }
    }
    let main = git_text(root, &["rev-parse", "--verify", "refs/heads/main"])
        .context("cannot create dev: no origin/dev or local main branch; create main or dev locally and retry merge submit")?;
    Ok((main, DevBootstrap::FromMain))
}

/// Fetch only the configured remote upstream. A local-only QA branch keeps
/// its existing workflow, including repositories with a backup-only remote.
fn fetch_qa_upstream(source: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    let tracking = git_text(
        source,
        &[
            "for-each-ref",
            "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    let mut fields = tracking.trim_end().split('\0');
    let remote = fields.next().unwrap_or_default();
    if remote.is_empty() || remote == "." {
        return Ok(None);
    }
    let remote_ref = fields.next().context("missing upstream branch")?;
    let tracking_ref = fields.next().context("missing tracking branch")?;
    anyhow::ensure!(
        remote_ref.starts_with("refs/heads/") && tracking_ref.starts_with("refs/remotes/"),
        "unsupported QA upstream for {branch}"
    );
    fetch_branch(source, remote, remote_ref, tracking_ref, branch)?;
    Ok(Some(tracking_ref.to_owned()))
}

fn fetch_branch(
    source: &Path,
    remote: &str,
    remote_ref: &str,
    tracking_ref: &str,
    branch: &str,
) -> anyhow::Result<()> {
    let fetched = Command::new("git")
        .current_dir(source)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            remote,
            &format!("+{remote_ref}:{tracking_ref}"),
        ])
        .output()
        .context("could not fetch QA upstream")?;
    anyhow::ensure!(
        fetched.status.success(),
        "could not fetch {tracking_ref} for {branch}; check remote access and retry merge submit. QA branch unchanged"
    );
    Ok(())
}

fn sync_target(
    source: &Path,
    branch: &str,
    local: &str,
) -> anyhow::Result<(String, Option<String>)> {
    let Some(tracking_ref) = fetch_qa_upstream(source, branch)? else {
        return Ok((local.to_owned(), None));
    };
    let head = git_text(source, &["rev-parse", "--verify", &tracking_ref])?;
    let upstream = head.trim();
    if is_ancestor(source, upstream, local)? {
        return Ok((local.to_owned(), None));
    }
    if is_ancestor(source, local, upstream)? {
        return Ok((upstream.to_owned(), None));
    }

    // Keep conflict resolution out of both the shared QA checkout and the
    // employee's unit. Reuse the exact merge on retries after a failed rebase.
    let dir = git_text(source, &["rev-parse", "--absolute-git-dir"])?;
    let path = Path::new(dir.trim()).join("goddard-qa-sync");
    let checkout = path.to_str().context("invalid QA sync path")?;
    if !path.try_exists()? {
        git_success(source, &["worktree", "add", "--detach", checkout, local])?;
    }
    let instructions = format!(
        "Resolve the integration merge in {checkout}, stage the resolution, run git commit --no-edit there, verify and retry goddard-agent merge submit from the employee worktree. Leave the shared QA checkout unchanged."
    );
    no_operation(&path).with_context(|| instructions.clone())?;
    clean_status(&path, "all", "QA sync checkout")?;
    anyhow::ensure!(
        git_text(&path, &["branch", "--show-current"])?
            .trim()
            .is_empty(),
        "expected detached QA sync checkout at {checkout}"
    );
    if git_text(&path, &["rev-parse", "HEAD"])?.trim() == local {
        let result = git_status(
            &path,
            &[
                "merge",
                "--no-edit",
                "--no-ff",
                "-m",
                &format!("Merge {tracking_ref} into {branch}"),
                upstream,
            ],
        )?;
        if !result.status.success() {
            bail!("{instructions} {}", command_error(&result));
        }
    }
    let head = git_text(&path, &["rev-parse", "HEAD"])?;
    let parents = git_text(&path, &["show", "-s", "--format=%P", head.trim()])?;
    anyhow::ensure!(
        parents.trim() == format!("{local} {upstream}"),
        "QA tips changed. Inspect and preserve the prior resolution in {checkout}, then remove that sync worktree and retry merge submit"
    );
    Ok((head.trim().to_owned(), Some(checkout.to_owned())))
}

fn prepare_unit(
    source: &Path,
    recorded_base: Option<&str>,
    source_head: &str,
    target: &str,
) -> anyhow::Result<String> {
    if !is_ancestor(source, target, source_head)? {
        let fork_base = recorded_base
            .and_then(|base| git_status(source, &["merge-base", "HEAD", base]).ok())
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|base| base.trim().to_owned());
        let output = match fork_base {
            // A prior attempt may already include QA history newer than the
            // recorded fork. Never replay those commits as employee work.
            Some(base) if !is_ancestor(source, &base, target)? => {
                git_capture(source, &["rebase", "--onto", target, &base])?
            }
            _ => git_capture(source, &["rebase", target])?,
        };
        if !output.status.success() {
            bail!(
                "Rebase failed in {}. Resolve conflicts there, continue the rebase, verify and retry goddard-agent merge submit. {}",
                source.display(),
                command_error(&output)
            );
        }
    }

    squash_unit(source, target)?;

    let rebased_head = git_text(source, &["rev-parse", "--verify", "HEAD"])?;
    let rebased_head = rebased_head.trim().to_owned();
    Ok(rebased_head)
}

/// Goddard's QA branch keeps one commit per submitted employee unit. Rebase
/// first so patch-equivalent commits have already disappeared, then preserve
/// each original message and carry every Test-Plan trailer onto the unit.
fn squash_unit(source: &Path, target: &str) -> anyhow::Result<()> {
    let output = git_text(
        source,
        &[
            "log",
            "--format=%B%x00",
            "--reverse",
            &format!("{target}..HEAD"),
        ],
    )?;
    let messages = output
        .split('\0')
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>();
    if messages.len() <= 1 {
        return Ok(());
    }
    let subject = messages[0]
        .lines()
        .find(|line| !line.trim().is_empty())
        .context("submitted commits have no subject")?;
    let plans = messages
        .iter()
        .flat_map(|message| message.lines())
        .map(str::trim)
        .filter(|line| line.starts_with("Test-Plan:"))
        .collect::<Vec<_>>();
    let first_body = messages[0].lines().skip(1).collect::<Vec<_>>().join("\n");
    let mut message = subject.to_owned();
    if !first_body.trim().is_empty() {
        message.push_str("\n\n");
        message.push_str(first_body.trim());
    }
    for note in messages.iter().skip(1) {
        message.push_str("\n\n---\n\n");
        message.push_str(note);
    }
    if !plans.is_empty() {
        message.push_str("\n\n");
        message.push_str(&plans.join("\n"));
        message.push('\n');
    }
    let reset = git_capture(source, &["reset", "--soft", target])?;
    if !reset.status.success() {
        bail!(
            "could not stage the submitted unit for squash: {}",
            command_error(&reset)
        );
    }
    let mut child = Command::new("git")
        .args(["commit", "--cleanup=verbatim", "-F", "-"])
        .current_dir(source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start the unit squash commit")?;
    std::io::Write::write_all(
        child.stdin.as_mut().expect("piped stdin"),
        message.as_bytes(),
    )?;
    drop(child.stdin.take());
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "could not create the submitted unit commit: {}",
            command_error(&output)
        );
    }
    Ok(())
}

fn verify(source: &Path, base: &str, head: &str) -> anyhow::Result<()> {
    git_success(source, &["diff", "--check", &format!("{base}..{head}")])?;
    let configured = git_capture(
        source,
        &["config", "--null", "--get-all", "agent-merge.verify"],
    )?;
    if configured.status.code() != Some(0) && configured.status.code() != Some(1) {
        bail!(
            "could not read agent-merge.verify: {}",
            command_error(&configured)
        );
    }
    let configured =
        String::from_utf8(configured.stdout).context("agent-merge.verify is not UTF-8")?;
    for command in configured.split('\0').filter(|command| !command.is_empty()) {
        let result = run_verification_command(source, command)?;
        if !result.status.success() {
            bail!(
                "verification failed ({command:?}): {}",
                output_text(&result.stdout, &result.stderr)
            );
        }
        let actual_head = git_text(source, &["rev-parse", "--verify", "HEAD"])?;
        if actual_head.trim() != head {
            bail!("verification changed HEAD; QA branch was not advanced");
        }
        clean(source).context("verification changed the submitting worktree")?;
        no_operation(source)?;
    }
    Ok(())
}

#[cfg(unix)]
fn run_verification_command(cwd: &Path, command: &str) -> anyhow::Result<std::process::Output> {
    Command::new("sh")
        .args(["-c", command])
        .current_dir(cwd)
        .output()
        .with_context(|| format!("could not run verification command {command:?}"))
}

#[cfg(windows)]
fn run_verification_command(cwd: &Path, command: &str) -> anyhow::Result<std::process::Output> {
    Command::new("cmd")
        .args(["/C", command])
        .current_dir(cwd)
        .output()
        .with_context(|| format!("could not run verification command {command:?}"))
}

fn find_branch_worktrees(root: &Path, branch: &str) -> anyhow::Result<Vec<PathBuf>> {
    let listing = git_text(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = Vec::new();
    let mut path = None;
    for field in listing.split('\0') {
        if let Some(worktree) = field.strip_prefix("worktree ") {
            path = Some(PathBuf::from(worktree));
        } else if field == format!("branch refs/heads/{branch}")
            && let Some(path) = path.take()
        {
            worktrees.push(path);
        }
    }
    Ok(worktrees)
}

pub(crate) fn is_ancestor(cwd: &Path, ancestor: &str, descendant: &str) -> anyhow::Result<bool> {
    let output = git_capture(cwd, &["merge-base", "--is-ancestor", ancestor, descendant])?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!(
            "could not compare submitted history: {}",
            command_error(&output)
        ),
    }
}

fn clean(cwd: &Path) -> anyhow::Result<()> {
    clean_status(cwd, "all", "submitting worktree")
}

pub(crate) fn clean_status(
    cwd: &Path,
    untracked_files: &str,
    checkout: &str,
) -> anyhow::Result<()> {
    let status = git_text(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            &format!("--untracked-files={untracked_files}"),
        ],
    )?;
    if !status.trim().is_empty() {
        bail!(
            "merge submit requires a clean {checkout} at {}; commit or clean these changes first:\n{}",
            cwd.display(),
            status.trim_end()
        );
    }
    Ok(())
}

pub(crate) fn no_operation(cwd: &Path) -> anyhow::Result<()> {
    for marker in [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "sequencer",
        "BISECT_START",
    ] {
        let path = git_text(cwd, &["rev-parse", "--git-path", marker])?;
        if cwd.join(path.trim()).exists() {
            bail!(
                "a Git operation is in progress in checkout {} ({marker}); resolve or abort it before submitting",
                cwd.display()
            );
        }
    }
    Ok(())
}

fn git_status(cwd: &Path, args: &[&str]) -> anyhow::Result<std::process::Output> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .with_context(|| format!("could not run git {}", args.join(" ")))
}

fn git_capture(cwd: &Path, args: &[&str]) -> anyhow::Result<std::process::Output> {
    let output = git_status(cwd, args)?;
    if output.status.success() || output.status.code() == Some(1) {
        Ok(output)
    } else {
        bail!("git {} failed: {}", args.join(" "), command_error(&output));
    }
}

pub(crate) fn git_text(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = git_status(cwd, args)?;
    if !output.status.success() {
        bail!("git {} failed: {}", args.join(" "), command_error(&output));
    }
    String::from_utf8(output.stdout).context("git returned non-UTF-8 output")
}

fn git_success(cwd: &Path, args: &[&str]) -> anyhow::Result<()> {
    let output = git_status(cwd, args)?;
    if !output.status.success() {
        bail!("git {} failed: {}", args.join(" "), command_error(&output));
    }
    Ok(())
}

pub(crate) fn command_error(output: &std::process::Output) -> String {
    output_text(&output.stdout, &output.stderr)
}

pub(crate) fn output_text(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(stderr).trim().to_owned();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stderr}\n{stdout}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => "command exited unsuccessfully".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    struct TempRepo(PathBuf);

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Path text the way submission errors render it: git's porcelain
    /// output uses forward slashes even on Windows.
    fn slashed(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {}: {}",
            args.join(" "),
            command_error(&output)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn commit(cwd: &Path, file: &str, contents: &str, message: &str) -> String {
        std::fs::write(cwd.join(file), contents).unwrap();
        git(cwd, &["add", file]);
        git(cwd, &["commit", "-m", message]);
        git(cwd, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn landing_fixture() -> (TempRepo, PathBuf, PathBuf, String) {
        // CI's %TEMP% resolves through an 8.3 name (RUNNER~1) while git
        // reports the canonical path — normalize once so error text matches.
        let root_dir = std::env::temp_dir().join(format!("goddard-merge-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root_dir).unwrap();
        let root = TempRepo(dunce::canonicalize(&root_dir).unwrap());
        let project = root.0.join("project");
        let employee = root.0.join("employee");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "--initial-branch=dev"]);
        git(&project, &["config", "core.autocrlf", "false"]);
        git(&project, &["config", "user.name", "Goddard Test"]);
        git(&project, &["config", "user.email", "test@goddard.local"]);
        let base = commit(&project, "base.txt", "base\n", "base");
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                employee.to_str().unwrap(),
                &base,
            ],
        );
        commit(&employee, "unit.txt", "unit\n", "fix: employee unit");
        (root, project, employee, base)
    }

    #[test]
    fn submission_publishes_staged_qa_checks_with_the_landed_commit() {
        use waku_vcs::qa_checks::{Branches, cli, replay};
        let (root, project, employee, base) = landing_fixture();
        let remote = root.0.join("qa.git");
        git(
            &project,
            &["clone", "--bare", ".", remote.to_str().unwrap()],
        );
        git(&remote, &["branch", "main", &base]);
        git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(
            &project,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        let cfg = Branches {
            ready: "next".into(),
            pending: "dev".into(),
            sync: true,
        };
        cfg.configure(&project).unwrap();
        cli(
            &employee,
            &["add".into(), "--text".into(), "Verify upload".into()],
        )
        .unwrap();
        assert!(cli(&project, &["list".into()]).unwrap() == "[]");
        let sha = submit(&project, &employee, Some(&base), "dev").unwrap();
        let checks = replay(&remote, "dev", &base, "refs/heads/dev").unwrap();
        assert_eq!(checks[0].commits, [sha]);
        assert_eq!(checks[0].text, "Verify upload");
        assert_eq!(
            cli(&project, &["list".into()]).unwrap(),
            cli(&employee, &["list".into()]).unwrap()
        );
    }
    fn track_qa(project: &Path) -> PathBuf {
        let remote = project.parent().unwrap().join("upstream");
        git(
            project,
            &["clone", project.to_str().unwrap(), remote.to_str().unwrap()],
        );
        git(&remote, &["config", "user.name", "Upstream"]);
        git(&remote, &["config", "user.email", "upstream@goddard.local"]);
        git(&remote, &["branch", "-m", "qa"]);
        git(
            project,
            &["remote", "add", "team", remote.to_str().unwrap()],
        );
        git(project, &["fetch", "team"]);
        git(project, &["branch", "--set-upstream-to=team/qa", "dev"]);
        remote
    }

    #[test]
    fn submission_fetches_tracked_qa_and_refuses_a_stale_landing() {
        let (_root, project, employee, base) = landing_fixture();
        let remote = track_qa(&project);
        let upstream = commit(&remote, "remote", "remote\n", "remote");
        let landed = submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(git(&project, &["rev-parse", "dev^"]).trim(), upstream);
        commit(&employee, "more", "more\n", "more");
        let ahead = submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(git(&project, &["rev-parse", "dev^"]).trim(), landed);
        commit(&employee, "last", "last\n", "last");
        git(&project, &["remote", "set-url", "team", "../missing"]);
        let error = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        assert!(error.to_string().contains("could not fetch"), "{error}");
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), ahead);
    }

    #[test]
    fn diverged_qa_preserves_both_histories_below_one_employee_unit() {
        let (_root, project, employee, base) = landing_fixture();
        let remote = track_qa(&project);
        let upstream = commit(&remote, "remote", "remote\n", "remote");
        let local = commit(&project, "local", "local\n", "approved");
        commit(&employee, "more", "more\n", "more");
        git(&project, &["config", "agent-merge.verify", "false"]);
        assert!(submit(&project, &employee, Some(&base), "dev").is_err());
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), local);
        git(&project, &["config", "--unset", "agent-merge.verify"]);
        submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(
            git(&project, &["show", "-s", "--format=%P", "dev^"]).trim(),
            format!("{local} {upstream}")
        );
        for name in ["remote", "local", "unit.txt", "more"] {
            assert!(project.join(name).exists());
        }
        assert_eq!(find_branch_worktrees(&project, "dev").unwrap().len(), 1);
        assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 2);
    }

    #[test]
    fn integration_conflict_is_resolved_in_isolation_then_resubmitted() {
        let (_root, project, employee, base) = landing_fixture();
        let remote = track_qa(&project);
        let upstream = commit(&remote, "base.txt", "remote\n", "remote");
        let local = commit(&project, "base.txt", "local\n", "approved");
        let original = git(&employee, &["rev-parse", "HEAD"]);
        let error = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        let checkout = PathBuf::from(git(&employee, &["rev-parse", "--absolute-git-dir"]).trim())
            .join("goddard-qa-sync");
        assert!(
            error.to_string().contains(checkout.to_str().unwrap()),
            "{error}"
        );
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), local);
        assert_eq!(git(&employee, &["rev-parse", "HEAD"]), original);
        no_operation(&project).unwrap();
        no_operation(&employee).unwrap();
        commit(&checkout, "base.txt", "both\n", "resolved");
        submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(
            git(&project, &["show", "-s", "--format=%P", "dev^"]).trim(),
            format!("{local} {upstream}")
        );
        assert_eq!(git(&project, &["show", "dev:base.txt"]).trim(), "both");
        assert!(!checkout.exists());
    }

    #[test]
    fn submission_preserves_unrelated_untracked_landing_files() {
        let (_root, project, employee, base) = landing_fixture();
        std::fs::create_dir_all(project.join(".ns-vite-build")).unwrap();
        std::fs::write(project.join(".ns-vite-build/output.js"), "build\n").unwrap();
        std::fs::write(project.join("build.aar"), "android\n").unwrap();
        assert!(git(&employee, &["status", "--porcelain"]).is_empty());

        let landed = submit(&project, &employee, Some(&base), "dev").unwrap();

        assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), landed);
        assert_eq!(
            std::fs::read_to_string(project.join("unit.txt")).unwrap(),
            "unit\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.join(".ns-vite-build/output.js")).unwrap(),
            "build\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.join("build.aar")).unwrap(),
            "android\n"
        );
    }

    #[test]
    fn submission_rejects_tracked_landing_changes_with_checkout_and_files() {
        let (_root, project, employee, base) = landing_fixture();
        std::fs::write(project.join("base.txt"), "local work\n").unwrap();
        for staged in [false, true] {
            if staged {
                git(&project, &["add", "base.txt"]);
            }
            let error = submit(&project, &employee, Some(&base), "dev")
                .unwrap_err()
                .to_string()
                .replace('\\', "/");
            assert!(error.contains("QA landing checkout"), "{error}");
            assert!(error.contains(&slashed(&project)), "{error}");
            assert!(error.contains("base.txt"), "{error}");
            assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), base);
            assert_eq!(
                std::fs::read_to_string(project.join("base.txt")).unwrap(),
                "local work\n"
            );
        }
    }

    #[test]
    fn submission_still_rejects_untracked_employee_files() {
        let (_root, project, employee, base) = landing_fixture();
        std::fs::write(employee.join("unfinished.txt"), "local work\n").unwrap();

        let error = submit(&project, &employee, Some(&base), "dev")
            .unwrap_err()
            .to_string()
            .replace('\\', "/");

        assert!(error.contains(&slashed(&employee)), "{error}");
        assert!(error.contains("unfinished.txt"), "{error}");
        assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), base);
    }

    #[test]
    fn submission_names_checkout_with_git_operation_in_progress() {
        let (_root, project, employee, base) = landing_fixture();
        for checkout in [&employee, &project] {
            let marker = git(checkout, &["rev-parse", "--git-path", "MERGE_HEAD"]);
            let marker = checkout.join(marker.trim());
            std::fs::write(&marker, format!("{base}\n")).unwrap();
            assert!(git(checkout, &["status", "--porcelain"]).is_empty());

            let error = submit(&project, &employee, Some(&base), "dev")
                .unwrap_err()
                .to_string()
                .replace('\\', "/");

            assert!(error.contains(&slashed(&checkout)), "{error}");
            assert!(error.contains("MERGE_HEAD"), "{error}");
            assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), base);
            std::fs::remove_file(marker).unwrap();
        }
    }

    #[test]
    fn submission_preserves_untracked_files_that_would_be_overwritten() {
        let (_root, project, employee, base) = landing_fixture();
        std::fs::write(project.join("unit.txt"), "local work\n").unwrap();

        let error = submit(&project, &employee, Some(&base), "dev")
            .unwrap_err()
            .to_string()
            .replace('\\', "/");

        assert!(error.contains(&slashed(&project)), "{error}");
        assert!(error.contains("unit.txt"), "{error}");
        assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), base);
        assert_eq!(
            std::fs::read_to_string(project.join("unit.txt")).unwrap(),
            "local work\n"
        );
    }

    #[test]
    fn submission_refuses_a_second_qa_checkout() {
        let (_root, project, employee, base) = landing_fixture();
        // `symbolic-ref` bypasses the checked-out-branch guard, leaving two
        // worktrees that both claim `dev` — landing in the first `worktree
        // list` match would strand the other's index as a staged revert.
        let dupe = project.with_file_name("dupe");
        git(
            &project,
            &["worktree", "add", "--detach", dupe.to_str().unwrap(), "dev"],
        );
        git(&dupe, &["symbolic-ref", "HEAD", "refs/heads/dev"]);
        assert!(git(&dupe, &["status", "--porcelain"]).is_empty());

        let error = submit(&project, &employee, Some(&base), "dev")
            .unwrap_err()
            .to_string()
            .replace('\\', "/");

        assert!(error.contains("multiple worktrees"), "{error}");
        assert!(error.contains(&slashed(&project)), "{error}");
        assert!(error.contains(&slashed(&dupe)), "{error}");
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), base);
        assert!(employee.join("unit.txt").exists());
    }

    #[test]
    fn first_submission_creates_dev_from_local_main_only_after_verification() {
        let (_root, project, employee, base) = landing_fixture();
        git(&project, &["branch", "-m", "main"]);
        let main = commit(&project, "new", "new", "advance main");
        git(&project, &["config", "agent-merge.verify", "exit 1"]);
        assert!(
            submit(&project, &employee, Some(&base), "dev")
                .unwrap_err()
                .to_string()
                .contains("verification failed")
        );
        assert_eq!(git(&project, &["branch", "--list", "dev"]), "");
        git(&project, &["config", "--unset", "agent-merge.verify"]);
        let landed = submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), landed);
        assert_eq!(git(&project, &["rev-parse", "dev^"]).trim(), main);
        assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), main);
        assert_eq!(
            git(
                &project,
                &["for-each-ref", "--format=%(upstream)", "refs/heads/dev"]
            )
            .trim(),
            ""
        );
    }

    #[test]
    fn first_submission_only_falls_back_to_main_when_origin_has_no_dev() {
        let (root, project, employee, base) = landing_fixture();
        git(&project, &["branch", "-m", "main"]);
        let remote = root.0.join("origin.git");
        git(
            &project,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        let err = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        assert!(err.to_string().contains("could not check origin"), "{err}");
        assert_eq!(git(&project, &["branch", "--list", "dev"]), "");
        git(&project, &["init", "--bare", remote.to_str().unwrap()]);
        submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(git(&project, &["rev-parse", "dev^"]).trim(), base);
        assert!(git(&remote, &["for-each-ref"]).is_empty());
    }

    #[test]
    fn first_submission_tracks_an_unfetched_origin_dev_without_pushing() {
        for single_branch in [false, true] {
            let (root, project, employee, base) = landing_fixture();
            let remote = root.0.join("origin");
            git(&project, &["clone", ".", remote.to_str().unwrap()]);
            git(&remote, &["config", "user.name", "Upstream"]);
            git(&remote, &["config", "user.email", "upstream@goddard.local"]);
            let upstream = commit(&remote, "remote", "remote", "remote");
            git(&project, &["branch", "-m", "main"]);
            git(
                &project,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            if single_branch {
                git(&project, &["remote", "set-branches", "origin", "main"]);
            }
            submit(&project, &employee, Some(&base), "dev").unwrap();
            for rev in ["dev^", "dev@{upstream}"] {
                assert_eq!(git(&project, &["rev-parse", rev]).trim(), upstream);
            }
            assert_eq!(git(&remote, &["rev-parse", "dev"]).trim(), upstream);
        }
    }

    #[test]
    fn first_submission_requires_main_and_respects_explicit_targets() {
        let (_root, project, employee, base) = landing_fixture();
        git(&project, &["branch", "-m", "trunk"]);
        let err = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        assert!(err.to_string().contains("create main or dev"), "{err}");
        git(&project, &["branch", "-m", "main"]);
        assert!(submit(&project, &employee, Some(&base), "qa").is_err());
        assert!(
            submit_for_owner(
                &project,
                &employee,
                Some(&base),
                "dev",
                false,
                None,
                |_, _| Ok(None)
            )
            .is_err()
        );
        assert_eq!(git(&project, &["branch", "--list", "dev", "qa"]), "");
    }

    #[test]
    fn submission_creates_a_managed_checkout_for_an_unchecked_qa_branch() {
        let (root, project, employee, base) = landing_fixture();
        git(&project, &["checkout", "-b", "main"]);
        std::fs::write(project.join("base.txt"), "local edit\n").unwrap();

        let landed = submit(&project, &employee, Some(&base), "dev").unwrap();
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), landed);
        assert!(find_branch_worktrees(&project, "dev").unwrap().is_empty());
        assert_eq!(
            std::fs::read_dir(root.0.join("worktrees/project"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(git(&project, &["rev-parse", "HEAD"]).trim(), base);
        assert_eq!(
            std::fs::read_to_string(project.join("base.txt")).unwrap(),
            "local edit\n"
        );
    }

    #[test]
    fn failed_verification_does_not_create_a_qa_checkout() {
        let (root, project, employee, base) = landing_fixture();
        git(&project, &["checkout", "-b", "main"]);
        git(&project, &["config", "agent-merge.verify", "exit 1"]);
        let error = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        assert!(error.to_string().contains("verification failed"), "{error}");
        assert!(!root.0.join("worktrees").exists());
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), base);
    }

    #[cfg(unix)]
    #[test]
    fn failed_fast_forward_removes_a_clean_temporary_checkout() {
        use std::os::unix::fs::PermissionsExt as _;

        let (root, project, employee, base) = landing_fixture();
        git(&project, &["checkout", "-b", "main"]);
        let hook = project.join(".git/hooks/post-checkout");
        std::fs::write(
            &hook,
            "#!/bin/sh\ntouch \"$(git rev-parse --git-path index.lock)\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let error = submit(&project, &employee, Some(&base), "dev").unwrap_err();
        assert!(
            error.to_string().contains("could not fast-forward"),
            "{error}"
        );
        assert!(error.to_string().contains("index.lock"), "{error}");
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), base);
        assert!(find_branch_worktrees(&project, "dev").unwrap().is_empty());
        assert_eq!(
            std::fs::read_dir(root.0.join("worktrees/project"))
                .unwrap()
                .count(),
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn submission_reports_a_preserved_checkout_after_landing() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_root, project, employee, base) = landing_fixture();
        git(&project, &["checkout", "-b", "main"]);
        let hook = project.join(".git/hooks/post-merge");
        std::fs::write(&hook, "#!/bin/sh\nprintf local > preserved.txt\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (landed, _, warning) = submit_for_owner(
            &project,
            &employee,
            Some(&base),
            "dev",
            true,
            None,
            |_, _| Ok(None),
        )
        .unwrap();
        let worktrees = find_branch_worktrees(&project, "dev").unwrap();
        let [checkout] = worktrees.as_slice() else {
            panic!("expected the temporary QA checkout to be preserved");
        };
        assert_eq!(git(checkout, &["rev-parse", "HEAD"]).trim(), landed);
        assert!(checkout.join("preserved.txt").exists());
        let warning = warning.unwrap().replace('\\', "/");
        assert!(warning.contains(&slashed(checkout)), "{warning}");
        assert!(warning.contains("local files or changes"), "{warning}");
    }

    #[test]
    fn submission_refuses_a_submitting_worktree_on_the_qa_branch() {
        let (_root, project, employee, base) = landing_fixture();
        // Attached to the QA branch, the worktree's own commits and rebases
        // drive it directly — no landing checkout, no verification gate.
        git(&employee, &["symbolic-ref", "HEAD", "refs/heads/dev"]);
        git(&employee, &["reset", "--hard", "HEAD"]);
        let unit = commit(&employee, "unit2.txt", "unit2\n", "feat: employee unit");
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), unit);

        let error = submit(&project, &employee, Some(&base), "dev")
            .unwrap_err()
            .to_string()
            .replace('\\', "/");

        assert!(error.contains("submitting worktree"), "{error}");
        assert!(error.contains("QA branch"), "{error}");
        assert_eq!(git(&project, &["rev-parse", "dev"]).trim(), unit);
    }

    #[test]
    fn submission_and_slash_land_share_a_repository_queue() {
        let (_root, project, employee, base) = landing_fixture();
        let slash_worktree = project.parent().unwrap().join("slash-land");
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                slash_worktree.to_str().unwrap(),
                &base,
            ],
        );
        commit(&slash_worktree, "slash.txt", "slash\n", "feat: slash land");
        let start = Arc::new(Barrier::new(3));
        let submit_job = {
            let start = start.clone();
            let project = project.clone();
            std::thread::spawn(move || {
                start.wait();
                submit(&project, &employee, Some(&base), "dev").unwrap()
            })
        };
        let land_job = {
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                waku_git::git_panel::land(
                    &slash_worktree,
                    Some("dev"),
                    waku_protocol::git::PullStrategy::Rebase,
                )
                .unwrap()
            })
        };
        start.wait();
        submit_job.join().unwrap();
        assert!(matches!(
            land_job.join().unwrap(),
            waku_protocol::git::LandOutcome::Landed { .. }
        ));
        assert!(project.join("unit.txt").exists());
        assert!(project.join("slash.txt").exists());
        assert!(git(&project, &["status", "--porcelain"]).trim().is_empty());
    }

    #[test]
    fn concurrent_submissions_serialize_deduplicate_and_preserve_trailers() {
        let root =
            TempRepo(std::env::temp_dir().join(format!("goddard-merge-{}", uuid::Uuid::new_v4())));
        let project = root.0.join("project");
        let dev = root.0.join("dev");
        let employee_a = root.0.join("employee-a");
        let employee_b = root.0.join("employee-b");
        let employee_c = root.0.join("employee-c");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "--initial-branch=main"]);
        git(&project, &["config", "user.name", "Goddard Test"]);
        git(&project, &["config", "user.email", "test@goddard.local"]);
        let base = commit(&project, "base.txt", "base\n", "base");
        git(&project, &["branch", "dev"]);
        git(&project, &["worktree", "add", dev.to_str().unwrap(), "dev"]);
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                employee_a.to_str().unwrap(),
                &base,
            ],
        );
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                employee_c.to_str().unwrap(),
                &base,
            ],
        );
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                employee_b.to_str().unwrap(),
                &base,
            ],
        );
        commit(&employee_a, "a.txt", "a\n", "feat: employee A");
        commit(
            &employee_a,
            "a-notes.txt",
            "notes\n",
            "docs: employee A details\n\nTest-Plan: inspect A on dev",
        );
        commit(&employee_b, "b.txt", "b\n", "feat: employee B");

        // The primary checkout is not the landing checkout and must be left alone.
        std::fs::write(project.join("base.txt"), "primary local work\n").unwrap();
        std::fs::write(project.join("build.aar"), "android\n").unwrap();
        std::fs::write(project.join(".git/MERGE_HEAD"), format!("{base}\n")).unwrap();

        let start = Arc::new(Barrier::new(3));
        let jobs = [employee_a.clone(), employee_b.clone()].map(|source| {
            let start = start.clone();
            let project = project.clone();
            let base = base.clone();
            std::thread::spawn(move || {
                start.wait();
                submit(&project, &source, Some(&base), "dev").unwrap()
            })
        });
        start.wait();
        for job in jobs {
            job.join().unwrap();
        }

        assert!(dev.join("a.txt").exists());
        assert!(dev.join("b.txt").exists());
        assert_eq!(
            std::fs::read_to_string(project.join("base.txt")).unwrap(),
            "primary local work\n"
        );
        assert!(project.join(".git/MERGE_HEAD").exists());
        assert_eq!(
            git(&dev, &["rev-list", "--count", &format!("{base}..HEAD")]).trim(),
            "2"
        );
        let message = git(&dev, &["log", "--format=%B", "--", "a.txt"]);
        assert!(message.contains("Test-Plan: inspect A on dev"));

        let before_retry = git(&dev, &["rev-parse", "HEAD"]);
        let retry = submit(&project, &employee_a, Some(&base), "dev").unwrap();
        assert_eq!(retry, before_retry.trim());
        assert_eq!(git(&dev, &["rev-parse", "HEAD"]), before_retry);

        commit(&employee_c, "c.txt", "c\n", "feat: employee C");
        git(
            &project,
            &["config", "--local", "agent-merge.verify", "false"],
        );
        let before_failed_verification = git(&dev, &["rev-parse", "HEAD"]);
        assert!(submit(&project, &employee_c, Some(&base), "dev").is_err());
        assert_eq!(
            git(&dev, &["rev-parse", "HEAD"]),
            before_failed_verification
        );
    }
}
