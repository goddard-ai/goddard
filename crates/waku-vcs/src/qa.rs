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
    ensure!(!branch.trim().is_empty(), "choose a QA branch");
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
    let session_id = Some(uuid::Uuid::new_v4());
    let worktree = waku_git::worktree::create(cwd, None, Some(sha), false, &[])?;
    Ok(QaCheckout {
        session_id,
        original_head: None,
        original_branch: None,
        base_branch,
        base_sha,
        qa_branch: branch,
        commit,
        worktree,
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

pub fn promote(cwd: &Path, checkout: &QaCheckout) -> anyhow::Result<()> {
    ensure!(
        checkout.original_head.is_none(),
        "Cannot promote a borrowed checkout"
    );
    unchanged(cwd, checkout)?;
    let b = crate::qa_checks::configured(cwd)?.context("QA configuration missing")?;
    ensure!(
        b.ready == checkout.base_branch && b.pending == checkout.qa_branch,
        "QA branches changed"
    );
    crate::qa_checks::replay(cwd, &b.pending, &checkout.base_sha, &checkout.commit.sha)?;
    b.advance(cwd, &checkout.base_sha, &checkout.commit.sha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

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
        assert!(promote(&second_checkout.worktree.path, &second_checkout).is_err());
        assert!(finish(&second_checkout.worktree.path, &second_checkout).is_err());
        assert_eq!(fs::read_to_string(&dirty).unwrap(), "keep");
        fs::remove_file(dirty).unwrap();
        let (refreshed, updated) = refresh(checkout.clone()).unwrap();
        assert_eq!(updated[0].version, 2);
        assert_eq!(refreshed.commit.sha, second);
        assert!(promote(&checkout.worktree.path, &checkout).is_err());
        finish(&refreshed.worktree.path, &refreshed).unwrap();
        finish(&second_checkout.worktree.path, &second_checkout).unwrap();
        promote(&approved.worktree.path, &approved).unwrap();
        finish(&approved.worktree.path, &approved).unwrap();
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
