//! Isolated QA snapshots. All Git work runs on the daemon worker.
use std::path::Path;

use anyhow::{Context as _, ensure};
use waku_protocol::workspace::{QaCheckout, QaConfig};

use crate::git_commit::{git_capture, git_optional_stdout, git_stdout, git_success};

pub(crate) fn remote_default(cwd: &Path) -> anyhow::Result<String> {
    let refs = git_stdout(cwd, &["ls-remote", "--symref", "origin", "HEAD"])?;
    let branch = refs
        .lines()
        .find_map(|line| {
            line.strip_prefix("ref: refs/heads/")?
                .strip_suffix("\tHEAD")
        })
        .context("origin does not advertise a default branch")?;
    crate::review::qa_branch_checked(branch)
}

fn local_branch(cwd: &Path, branch: &str) -> bool {
    git_capture(
        cwd,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok_and(|output| output.status.success())
}

pub fn defaults(cwd: &Path, preferred: &str) -> anyhow::Result<QaConfig> {
    let base = remote_default(cwd)?;
    let branch = [preferred, "qa", "dev"]
        .into_iter()
        .map(str::trim)
        .find(|branch| !branch.is_empty() && *branch != base && local_branch(cwd, branch))
        .unwrap_or(if base == "dev" { "qa" } else { "dev" })
        .to_owned();
    let package = std::fs::read_to_string(cwd.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let manager = if cwd.join("bun.lock").is_file() || cwd.join("bun.lockb").is_file() {
        "bun"
    } else if cwd.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if cwd.join("yarn.lock").is_file() {
        "yarn"
    } else {
        "npm"
    };
    let script = package
        .as_ref()
        .and_then(|package| package.get("scripts"))
        .and_then(|scripts| {
            ["dev", "start"]
                .into_iter()
                .find(|key| scripts.get(key).is_some_and(|v| v.is_string()))
        });
    let existing = crate::qa_checks::configured(cwd)?;
    let user = crate::command_env::search_path_command("gh")
        .args(["api", "user", "--jq", ".login"])
        .current_dir(cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let branch = existing
        .as_ref()
        .map(|b| b.pending.clone())
        .unwrap_or_else(|| {
            if !local_branch(cwd, "dev") {
                user.map(|u| format!("dev/{u}")).unwrap_or(branch)
            } else {
                branch
            }
        });
    Ok(QaConfig {
        ready_branch: existing
            .as_ref()
            .map_or_else(|| "next".into(), |b| b.ready.clone()),
        local_only: existing.is_some_and(|b| !b.sync),
        branch,
        dev_command: script
            .map(|script| format!("{manager} run {script}"))
            .unwrap_or_default(),
        install_command: if package.is_some() {
            match manager {
                "npm" if cwd.join("package-lock.json").is_file() => "npm ci".into(),
                "pnpm" => "pnpm install --frozen-lockfile".into(),
                "bun" => "bun install --frozen-lockfile".into(),
                _ => format!("{manager} install"),
            }
        } else {
            String::new()
        },
        ..Default::default()
    })
}

pub fn start(cwd: &Path, branch: &str) -> anyhow::Result<QaCheckout> {
    start_review(cwd, branch, uuid::Uuid::new_v4())
}

pub fn start_review(
    cwd: &Path,
    branch: &str,
    session_id: uuid::Uuid,
) -> anyhow::Result<QaCheckout> {
    ensure!(!branch.trim().is_empty(), "choose a QA branch");
    let _lock = crate::qa_promotion::lock_repository(cwd)?;
    let branch = crate::review::qa_branch_checked(branch)?;
    let b = crate::qa_checks::configured(cwd)?
        .context("Configure QA branches before starting a session")?;
    ensure!(branch == b.pending, "Choose the configured pending branch");
    b.sync_heads(cwd)?;
    let sha = git_stdout(cwd, &["rev-parse", &format!("refs/heads/{}", b.ready)])?;
    let (base_branch, base_sha) = (b.ready, sha.trim().to_owned());
    ensure!(
        local_branch(cwd, &branch),
        "local QA branch {branch} does not exist"
    );
    let source = format!("refs/heads/{branch}");
    let tip = git_stdout(cwd, &["rev-parse", &source])?;
    let sha = tip.trim();
    ensure!(sha != base_sha, "there are no commits waiting for QA");
    ensure!(
        git_capture(cwd, &["merge-base", "--is-ancestor", &base_sha, sha])?
            .status
            .success(),
        "{branch} has diverged from {base_branch}; reconcile the branches before starting QA"
    );
    crate::qa_checks::replay(cwd, &branch, &base_sha, sha)?;
    let commit = crate::git_panel::commit(cwd, sha)?;
    let worktree = waku_git::worktree::create(cwd, None, Some(sha), false, &[])?;
    if let Err(error) = crate::qa_promotion::mark_checkout(cwd, &worktree.path, session_id) {
        waku_git::worktree::remove(&worktree.path, false).with_context(|| {
            format!(
                "Could not register QA checkout ({error}). Checkout kept at {}",
                worktree.path.display()
            )
        })?;
        return Err(error.context("Could not register QA checkout ownership"));
    }
    Ok(QaCheckout {
        session_id: Some(session_id),
        original_head: None,
        original_branch: None,
        base_branch,
        base_sha,
        qa_branch: branch,
        commit,
        worktree,
    })
}

pub use crate::qa_promotion::verify_review_owner;

/// Recreate a disappeared dedicated checkout without changing the tested commit.
pub fn recreate_review(project: &Path, previous: &QaCheckout) -> anyhow::Result<QaCheckout> {
    let _lock = crate::qa_promotion::lock_repository(project)?;
    ensure!(
        !previous.worktree.path.try_exists()?
            && previous.original_head.is_none()
            && previous.original_branch.is_none(),
        "Inspect the original QA checkout before replacing it"
    );
    let session = previous.session_id.context("Missing QA session identity")?;
    let sha = &previous.commit.sha;
    let worktree = waku_git::worktree::create(project, None, Some(sha), false, &[])?;
    if let Err(error) = crate::qa_promotion::mark_checkout(project, &worktree.path, session) {
        waku_git::worktree::remove(&worktree.path, false).with_context(|| {
            format!(
                "Could not register replacement checkout ({error}). Checkout kept at {}",
                worktree.path.display()
            )
        })?;
        return Err(error);
    }
    Ok(QaCheckout {
        worktree,
        ..previous.clone()
    })
}

fn journal_path(cwd: &Path) -> anyhow::Result<std::path::PathBuf> {
    let path = git_stdout(cwd, &["rev-parse", "--absolute-git-dir"])?;
    Ok(std::path::PathBuf::from(path.trim()).join("goddard-qa-checkout.json"))
}

/// Return a borrowed checkout only when its tested identity is still intact.
pub fn finish(cwd: &Path, checkout: &QaCheckout) -> anyhow::Result<()> {
    if let Some(head) = &checkout.original_head {
        let journal = journal_path(cwd)?;
        let saved = if journal.exists() {
            Some(serde_json::from_slice::<QaCheckout>(&std::fs::read(
                &journal,
            )?)?)
        } else {
            None
        };
        if let Some(saved) = &saved {
            ensure!(
                saved.commit.sha == checkout.commit.sha
                    && saved.original_head == checkout.original_head
                    && saved.original_branch == checkout.original_branch
                    && saved.session_id == checkout.session_id,
                "QA recovery identity changed"
            );
        }
        ensure!(
            std::fs::canonicalize(cwd)? == std::fs::canonicalize(&checkout.worktree.path)?,
            "QA checkout identity changed"
        );
        // A crash after restoring HEAD but before clearing the journal is retryable.
        let current_branch = git_optional_stdout(cwd, &["symbolic-ref", "--quiet", "HEAD"])?
            .map(|s| s.trim().to_owned());
        if git_stdout(cwd, &["rev-parse", "HEAD"])?.trim() == head
            && current_branch == checkout.original_branch
        {
            ensure!(
                git_stdout(cwd, &["status", "--porcelain", "--untracked-files=all"])?
                    .trim()
                    .is_empty(),
                "restored checkout has changes; preserve it for recovery"
            );
            if saved.is_some() {
                std::fs::remove_file(journal)?;
            }
            return Ok(());
        }
        ensure!(
            saved.is_some(),
            "QA recovery record missing; checkout preserved"
        );
        unchanged(cwd, checkout)?;
        if let Some(branch) = &checkout.original_branch {
            ensure!(
                git_stdout(cwd, &["rev-parse", branch])?.trim() == head,
                "original branch moved; checkout preserved for recovery"
            );
            let name = branch
                .strip_prefix("refs/heads/")
                .context("invalid original branch")?;
            git_success(cwd, &["checkout", "--no-overwrite-ignore", name])?;
        } else {
            git_success(
                cwd,
                &["checkout", "--no-overwrite-ignore", "--detach", head],
            )?;
        }
        std::fs::remove_file(journal)?;
    } else {
        let _lock = crate::qa_promotion::lock_repository(cwd)?;
        unchanged(cwd, checkout)?;
        waku_git::worktree::remove(cwd, false)?;
    }
    Ok(())
}

/// Check the tested worktree, not another checkout of the project.
pub fn unchanged(cwd: &Path, checkout: &QaCheckout) -> anyhow::Result<()> {
    ensure!(
        std::fs::canonicalize(cwd)? == std::fs::canonicalize(&checkout.worktree.path)?,
        "QA worktree identity changed"
    );
    ensure!(
        git_stdout(cwd, &["rev-parse", "HEAD"])?.trim() == checkout.commit.sha,
        "the QA checkout's commit changed; start a fresh QA session"
    );
    ensure!(
        git_optional_stdout(cwd, &["symbolic-ref", "--quiet", "HEAD"])?.is_none(),
        "the QA checkout must remain detached"
    );
    ensure!(
        git_stdout(cwd, &["status", "--porcelain", "--untracked-files=all"])?
            .trim()
            .is_empty(),
        "the QA checkout has changes; submit corrections through the QA branch and test them in a fresh session"
    );
    git_success(
        cwd,
        &[
            "merge-base",
            "--is-ancestor",
            &checkout.base_sha,
            &checkout.commit.sha,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qa_promotion::{self, Approval, Candidate, Cleanup, RefObservation};
    use std::{fs, path::PathBuf};
    use uuid::Uuid;

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        remote: PathBuf,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    fn git(cwd: &Path, args: &[&str]) -> String {
        git_stdout(cwd, args).unwrap()
    }
    fn commit(cwd: &Path, name: &str) -> String {
        fs::write(cwd.join(name), name).unwrap();
        git(cwd, &["add", name]);
        git(cwd, &["commit", "-qm", name]);
        git(cwd, &["rev-parse", "HEAD"]).trim().to_owned()
    }
    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("goddard-qa-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let remote = root.join("remote.git");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "QA Tester"]);
        git(&repo, &["config", "user.email", "qa@example.test"]);
        commit(&repo, "base");
        git(&repo, &["clone", "--bare", ".", remote.to_str().unwrap()]);
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&repo, &["checkout", "-b", "dev"]);
        Fixture { root, repo, remote }
    }
    #[test]
    fn batch_notes_survive_partial_promotion_and_replay_in_a_clean_clone() {
        use crate::qa_checks::*;
        let f = fixture();
        let repo = &f.repo;
        let b = Branches {
            pending: "dev".into(),
            ready: "next".into(),
            sync: true,
        };
        b.configure(repo).unwrap();
        let initial = git(repo, &["rev-parse", "HEAD"]).trim().to_string();
        cli(
            repo,
            &[
                "add".into(),
                "--text".into(),
                "Retry".into(),
                "--scenario".into(),
                "failed-upload".into(),
            ],
        )
        .unwrap();
        let first = commit(repo, "uploads");
        attach(repo, &b, &initial, &first).unwrap();
        clear(repo).unwrap();
        b.publish(repo).unwrap();
        let approved = start(repo, "dev").unwrap();
        let (candidate, _) = qa_promotion::review_candidate(repo, &approved).unwrap();
        let checkout = start(repo, "dev").unwrap();
        let checks = replay(repo, "dev", &initial, &first).unwrap();
        cli(repo, &["retest".into(), checks[0].id.clone()]).unwrap();
        let second = commit(repo, "fix");
        assert!(replay(repo, "dev", &first, &second).is_err());
        attach(repo, &b, &first, &second).unwrap();
        clear(repo).unwrap();
        b.publish(repo).unwrap();
        let second_checkout = start(repo, "dev").unwrap();
        assert_eq!(second_checkout.commit.sha, second);
        assert_ne!(second_checkout.worktree.path, *repo);
        assert!(second_checkout.original_head.is_none());
        let dirty = second_checkout.worktree.path.join("correction");
        fs::write(&dirty, "keep").unwrap();
        assert!(qa_promotion::review_candidate(repo, &second_checkout).is_err());
        assert!(finish(&second_checkout.worktree.path, &second_checkout).is_err());
        assert_eq!(fs::read_to_string(&dirty).unwrap(), "keep");
        fs::remove_file(dirty).unwrap();
        let (refreshed, updated) = refresh(checkout.clone()).unwrap();
        assert_eq!(updated[0].version, 2);
        assert_eq!(refreshed.commit.sha, second);
        assert!(qa_promotion::review_candidate(repo, &checkout).is_err());
        finish(&refreshed.worktree.path, &refreshed).unwrap();
        finish(&second_checkout.worktree.path, &second_checkout).unwrap();
        assert_eq!(
            qa_promotion::review_candidate(repo, &approved).unwrap().0,
            candidate
        );
        let journal = f.root.join("promotion");
        let id = Uuid::new_v4();
        let receipt =
            qa_promotion::deliver(repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(receipt.verified, "{receipt:?}");
        assert_eq!(receipt.local_ready, RefObservation::At(first.clone()));
        assert_eq!(receipt.origin_ready, Some(RefObservation::At(first)));
        assert_eq!(receipt.cleanup, Cleanup::Pending);
        assert_eq!(
            qa_promotion::retry_cleanup(repo, &journal, id, |_| Ok(()))
                .unwrap()
                .cleanup,
            Cleanup::Complete
        );
        let clone = f.root.join("fresh");
        git(
            repo,
            &["clone", f.remote.to_str().unwrap(), clone.to_str().unwrap()],
        );
        b.configure(&clone).unwrap();
        let pending = replay(&clone, "dev", "next", "dev").unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].scenario.as_deref(), Some("failed-upload"));
        assert_eq!(pending[0].commits, [second]);
        assert_eq!(git(&clone, &["rev-parse", "main"]).trim(), initial);
    }
    fn approve_fixture(_: Uuid, _: &Candidate) -> anyhow::Result<Approval> {
        Ok(Approval {
            reviewer_id: "human-fixture".into(),
            proof_id: "review-fixture".into(),
        })
    }

    fn empty_batch(f: &Fixture, sync: bool) -> (QaCheckout, String) {
        let branches = crate::qa_checks::Branches {
            pending: "dev".into(),
            ready: "next".into(),
            sync,
        };
        branches.configure(&f.repo).unwrap();
        let base = git(&f.repo, &["rev-parse", "HEAD"]);
        let revision = commit(&f.repo, "feature");
        crate::qa_checks::attach(&f.repo, &branches, &base, &revision).unwrap();
        branches.publish(&f.repo).unwrap();
        (start(&f.repo, "dev").unwrap(), revision)
    }

    #[test]
    fn local_promotion_binds_human_approval_manifest_and_checkout() {
        let f = fixture();
        let (checkout, revision) = empty_batch(&f, false);
        git(
            &f.repo,
            &[
                "remote",
                "set-url",
                "origin",
                f.root.join("offline.git").to_str().unwrap(),
            ],
        );
        let (candidate, checks) = qa_promotion::review_candidate(&f.repo, &checkout).unwrap();
        assert!(checks.is_empty());
        let journal = f.root.join("journal");
        let id = Uuid::new_v4();
        let denied = qa_promotion::deliver(&f.repo, &journal, id, &candidate, |_, _| {
            anyhow::bail!("human approval is missing")
        });
        assert!(denied.is_err());
        assert!(
            qa_promotion::receipt(&f.repo, &journal, id)
                .unwrap()
                .is_none()
        );
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), checkout.base_sha);

        let notes = "--ref=refs/notes/goddard/checks/dev";
        let note = git(&f.repo, &["notes", notes, "show", &revision]);
        git(
            &f.repo,
            &["notes", notes, "add", "-f", "-m", "malformed", &revision],
        );
        assert!(qa_promotion::review_candidate(&f.repo, &checkout).is_err());
        let stale =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(!stale.verified);
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), checkout.base_sha);
        git(
            &f.repo,
            &["notes", notes, "add", "-f", "-m", &note, &revision],
        );

        git(&f.repo, &["checkout", "next"]);
        let busy =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(busy.problem.unwrap().contains("checked out"));
        git(&f.repo, &["checkout", "dev"]);
        let delivered =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(delivered.verified, "{delivered:?}");
        assert_eq!(delivered.origin_ready, None);
        assert!(git(&f.remote, &["for-each-ref", "refs/heads/next"]).is_empty());
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), revision);

        fs::write(f.repo.join(".git/info/exclude"), "user-edit\n").unwrap();
        let file = checkout.worktree.path.join("user-edit");
        fs::write(&file, "keep").unwrap();
        let kept = qa_promotion::retry_cleanup(&f.repo, &journal, id, |_| Ok(())).unwrap();
        assert!(kept.verified);
        assert!(matches!(kept.cleanup, Cleanup::NeedsAttention(_)));
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
        fs::remove_file(&file).unwrap();
        let cleanup = qa_promotion::retry_cleanup(&f.repo, &journal, id, |_| Ok(())).unwrap();
        assert_eq!(cleanup.cleanup, Cleanup::Complete);
        // A duplicate retry after checkout removal returns the original receipt.
        let duplicate = qa_promotion::deliver(&f.repo, &journal, id, &candidate, |_, _| {
            panic!("verified delivery should not run the proof guard")
        })
        .unwrap();
        assert_eq!(duplicate.cleanup, Cleanup::Complete);
        let mut changed = candidate;
        changed.ready_branch = "other".into();
        assert!(qa_promotion::deliver(&f.repo, &journal, id, &changed, approve_fixture).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn synced_promotion_recovers_after_origin_advances_and_local_update_fails() {
        use std::os::unix::fs::PermissionsExt as _;

        fn install_hook(path: &Path, script: &str) {
            fs::write(path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }

        let f = fixture();
        let (checkout, revision) = empty_batch(&f, true);
        let (candidate, _) = qa_promotion::review_candidate(&f.repo, &checkout).unwrap();
        let journal = f.root.join("journal");
        let id = Uuid::new_v4();
        let remote_hook = f.remote.join("hooks/pre-receive");
        install_hook(&remote_hook, "#!/bin/sh\nexit 1\n");
        let denied =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(!denied.verified);
        assert!(denied.problem.unwrap().contains("hook rejected"));
        assert_eq!(denied.origin_ready, Some(RefObservation::Missing));
        assert!(denied.can_review_again);
        fs::remove_file(&remote_hook).unwrap();

        let local_hook = f.repo.join(".git/hooks/reference-transaction");
        install_hook(&local_hook, "#!/bin/sh\ntest \"$1\" != prepared\n");
        let interrupted =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(!interrupted.verified);
        assert!(!interrupted.can_review_again);
        assert!(qa_promotion::supersede_rejected(&f.repo, &journal, id).is_err());
        assert_eq!(
            interrupted.origin_ready,
            Some(RefObservation::At(revision.clone()))
        );
        assert_eq!(
            interrupted.local_ready,
            RefObservation::At(checkout.base_sha.clone())
        );
        assert!(
            qa_promotion::receipt(&f.repo, &journal, id)
                .unwrap()
                .unwrap()
                .problem
                .is_some()
        );
        fs::remove_file(&local_hook).unwrap();

        install_hook(&remote_hook, "#!/bin/sh\nexit 1\n");
        let fresh_proof = qa_promotion::deliver(&f.repo, &journal, id, &candidate, |_, _| {
            anyhow::bail!("proof invalidated")
        });
        assert!(fresh_proof.is_err());
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), checkout.base_sha);
        let resumed =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(resumed.verified, "{resumed:?}");
        assert_eq!(resumed.local_ready, RefObservation::At(revision.clone()));
        assert_eq!(resumed.origin_ready, Some(RefObservation::At(revision)));
    }

    #[cfg(unix)]
    #[test]
    fn rejected_origin_write_can_be_superseded_after_destination_drift() {
        use std::os::unix::fs::PermissionsExt as _;

        let f = fixture();
        let (checkout, _) = empty_batch(&f, true);
        let (candidate, _) = qa_promotion::review_candidate(&f.repo, &checkout).unwrap();
        let journal = f.root.join("journal");
        let id = Uuid::new_v4();
        let hook = f.remote.join("hooks/pre-receive");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        let rejected =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(rejected.can_review_again, "{rejected:?}");

        // Model a restart with a journal that recorded the attempt but no
        // result. A subsequent rejection cannot erase that earlier uncertainty.
        let uncertain_id = Uuid::new_v4();
        qa_promotion::deliver(&f.repo, &journal, uncertain_id, &candidate, approve_fixture)
            .unwrap();
        let repository_journal = fs::read_dir(&journal)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let path = repository_journal.join(format!("{uncertain_id}.json"));
        let mut interrupted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        interrupted
            .as_object_mut()
            .unwrap()
            .remove("origin_rejected");
        fs::write(&path, serde_json::to_vec(&interrupted).unwrap()).unwrap();
        let uncertain =
            qa_promotion::deliver(&f.repo, &journal, uncertain_id, &candidate, approve_fixture)
                .unwrap();
        assert!(!uncertain.can_review_again);
        assert!(qa_promotion::supersede_rejected(&f.repo, &journal, uncertain_id).is_err());

        let second = f.root.join("another.git");
        git(&f.repo, &["clone", "--bare", ".", second.to_str().unwrap()]);
        git(
            &f.repo,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                second.to_str().unwrap(),
            ],
        );
        let stale =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(stale.problem.unwrap().contains("Origin changed"));
        assert!(qa_promotion::supersede_unstarted(&f.repo, &journal, id).is_ok_and(|safe| !safe));
        qa_promotion::supersede_rejected(&f.repo, &journal, id).unwrap();
        assert!(qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).is_err());
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), checkout.base_sha);
        assert_eq!(git(&second, &["rev-parse", "next"]), checkout.base_sha);
    }

    #[test]
    fn changed_origin_ready_or_destination_requires_a_new_review() {
        let f = fixture();
        let (checkout, revision) = empty_batch(&f, true);
        let (candidate, _) = qa_promotion::review_candidate(&f.repo, &checkout).unwrap();
        git(&f.remote, &["update-ref", "refs/heads/next", &revision]);

        let journal = f.root.join("journal");
        let id = Uuid::new_v4();
        let moved =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(!moved.verified);
        assert!(moved.problem.unwrap().contains("Origin ready moved"));
        assert_eq!(git(&f.repo, &["rev-parse", "next"]), checkout.base_sha);

        let second = f.root.join("another.git");
        git(&f.repo, &["clone", "--bare", ".", second.to_str().unwrap()]);
        git(
            &f.repo,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                second.to_str().unwrap(),
            ],
        );
        let changed =
            qa_promotion::deliver(&f.repo, &journal, id, &candidate, approve_fixture).unwrap();
        assert!(!changed.verified);
        assert!(changed.problem.unwrap().contains("Origin changed"));
        assert_eq!(git(&second, &["rev-parse", "next"]), checkout.base_sha);
    }

    #[test]
    fn borrowed_checkout_restores_and_preserves_local_work() {
        let f = fixture();
        let first = commit(&f.repo, "first");
        let original = commit(&f.repo, "later");
        assert!(start(&f.repo, "dev").is_err());
        let q = QaCheckout {
            session_id: Some(uuid::Uuid::new_v4()),
            original_head: Some(original.clone()),
            original_branch: Some("refs/heads/dev".into()),
            base_branch: "main".into(),
            base_sha: git(&f.repo, &["rev-parse", "main"]).trim().into(),
            qa_branch: "dev".into(),
            commit: crate::git_panel::commit(&f.repo, &first).unwrap(),
            worktree: waku_protocol::git::CreatedWorktree {
                path: f.repo.clone(),
                name: "primary".into(),
                lfs_skipped: false,
            },
        };
        git(&f.repo, &["checkout", "--detach", &first]);
        fs::write(
            journal_path(&f.repo).unwrap(),
            serde_json::to_vec(&q).unwrap(),
        )
        .unwrap();
        fs::write(f.repo.join("correction"), "keep").unwrap();
        assert!(finish(&f.repo, &q).is_err());
        assert!(journal_path(&f.repo).unwrap().exists());
        fs::remove_file(f.repo.join("correction")).unwrap();
        finish(&f.repo, &q).unwrap();
        finish(&f.repo, &q).unwrap(); // Retrying after the journal was cleared is safe.
        assert_eq!(git(&f.repo, &["branch", "--show-current"]).trim(), "dev");
        assert_eq!(git(&f.repo, &["rev-parse", "HEAD"]).trim(), original);
        assert!(!journal_path(&f.repo).unwrap().exists());
    }
    #[test]
    fn defaults_keep_commands_editable_and_never_choose_the_default_branch() {
        let f = fixture();
        fs::write(f.repo.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        fs::write(f.repo.join("pnpm-lock.yaml"), "").unwrap();
        let config = defaults(&f.repo, "main").unwrap();
        assert_eq!(config.branch, "dev");
        assert_eq!(config.ready_branch, "next");
        assert_eq!(config.dev_command, "pnpm run dev");
        assert_eq!(config.install_command, "pnpm install --frozen-lockfile");
    }
}

pub fn pending_distance(checkout: &QaCheckout) -> anyhow::Result<usize> {
    let cwd = &checkout.worktree.path;
    let target = format!("refs/heads/{}", checkout.qa_branch);
    git_success(
        cwd,
        &["merge-base", "--is-ancestor", &checkout.commit.sha, &target],
    )
    .context("Pending history diverged")?;
    Ok(git_stdout(
        cwd,
        &[
            "rev-list",
            "--count",
            &format!("{}..{target}", checkout.commit.sha),
        ],
    )?
    .trim()
    .parse()?)
}
pub fn refresh(
    mut checkout: QaCheckout,
) -> anyhow::Result<(QaCheckout, Vec<crate::qa_checks::Check>)> {
    ensure!(
        checkout.original_head.is_none(),
        "Refresh requires a dedicated QA checkout"
    );
    let cwd = &checkout.worktree.path;
    let _lock = crate::qa_promotion::lock_repository(cwd)?;
    unchanged(cwd, &checkout)?;
    let target = git_stdout(
        cwd,
        &["rev-parse", &format!("refs/heads/{}", checkout.qa_branch)],
    )?;
    let target = target.trim();
    git_success(
        cwd,
        &["merge-base", "--is-ancestor", &checkout.commit.sha, target],
    )
    .context("Pending history diverged")?;
    let checks = crate::qa_checks::replay(cwd, &checkout.qa_branch, &checkout.base_sha, target)?;
    checkout.commit = crate::git_panel::commit(cwd, target)?;
    git_success(
        cwd,
        &["checkout", "--no-overwrite-ignore", "--detach", target],
    )?;
    Ok((checkout, checks))
}
