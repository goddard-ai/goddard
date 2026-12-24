//! Per-project backup destinations confirmed by a desktop user.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, bail, ensure};
use parking_lot::Mutex;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use waku_git::process::GitCommand as _;
use waku_protocol::landing::{
    MergeSubmitBackupAttempt, MergeSubmitBackupOutcome, MergeSubmitBackupProject,
    MergeSubmitBackupRemote, MergeSubmitBackupState, MergeSubmitBackupTarget,
};

#[derive(Debug)]
pub(crate) struct MergeSubmitBackups {
    directory: PathBuf,
    locks: Mutex<HashMap<Uuid, Arc<Mutex<()>>>>,
}

impl MergeSubmitBackups {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            directory: data_dir.join("merge-submit-backups"),
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn inspect(
        &self,
        id: Uuid,
        cwd: &Path,
        qa_branch: String,
    ) -> anyhow::Result<MergeSubmitBackupProject> {
        let list = git_read(cwd, &["remote"])?;
        let remotes = list
            .lines()
            .filter_map(|name| push_remote(cwd, name).ok())
            .collect();
        Ok(MergeSubmitBackupProject {
            qa_branch,
            remotes,
            state: self.load(id)?,
        })
    }

    pub(crate) fn configure(
        &self,
        id: Uuid,
        cwd: &Path,
        current_qa: &str,
        target: Option<MergeSubmitBackupTarget>,
    ) -> anyhow::Result<()> {
        let lock = self.project_lock(id);
        let _guard = lock.lock();
        let Some(mut target) = target else {
            return match fs::remove_file(self.path(id)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error).context("could not disable Merge Submit backup"),
            };
        };

        ensure!(
            target.qa_branch == current_qa,
            "The QA branch changed. Confirm the backup destination again."
        );
        validate_branch(cwd, &target.branch)?;
        target.remote = confirm_remote(cwd, &target.remote)?;
        if self.load(id)?.is_some_and(|state| state.target == target) {
            return Ok(());
        }
        self.save(
            id,
            &MergeSubmitBackupState {
                target,
                last_backed_up: None,
                pending: None,
            },
        )
    }

    pub(crate) fn after_submit(
        &self,
        id: Uuid,
        cwd: &Path,
        sha: &str,
        submitted_branch: &str,
        current_qa: impl FnOnce() -> Option<String>,
    ) -> Option<MergeSubmitBackupOutcome> {
        let lock = self.project_lock(id);
        let _guard = lock.lock();
        match self.load(id) {
            Ok(Some(mut state)) => {
                let current_qa = current_qa();
                let eligible = current_qa.as_deref() == Some(submitted_branch);
                Some(self.attempt(
                    id,
                    cwd,
                    &mut state,
                    sha,
                    eligible.then_some(submitted_branch),
                ))
            }
            Ok(None) => None,
            Err(error) => Some(MergeSubmitBackupOutcome::Failed {
                remote: String::new(),
                branch: String::new(),
                error: error.to_string(),
            }),
        }
    }

    pub(crate) fn retry(
        &self,
        id: Uuid,
        cwd: &Path,
        current_qa: &str,
    ) -> anyhow::Result<(String, MergeSubmitBackupOutcome)> {
        let lock = self.project_lock(id);
        let _guard = lock.lock();
        let mut state = self.load(id)?.context("Merge Submit backup is off")?;
        let sha = state
            .pending
            .as_ref()
            .context("There is no pending Merge Submit backup")?
            .sha
            .clone();
        ensure!(
            crate::agent_merge::is_ancestor(cwd, &sha, &format!("refs/heads/{current_qa}"))?,
            "The pending commit is no longer on the QA branch."
        );
        let outcome = self.attempt(id, cwd, &mut state, &sha, Some(current_qa));
        Ok((sha, outcome))
    }

    fn attempt(
        &self,
        id: Uuid,
        cwd: &Path,
        state: &mut MergeSubmitBackupState,
        sha: &str,
        qa_branch: Option<&str>,
    ) -> MergeSubmitBackupOutcome {
        let result = (|| {
            // Save the exact commit first so a disconnect or restart can retry it.
            state.pending = Some(MergeSubmitBackupAttempt {
                sha: sha.to_owned(),
                error: None,
            });
            self.save(id, state)?;
            ensure!(
                qa_branch == Some(state.target.qa_branch.as_str()),
                "The QA branch changed. Confirm the backup destination again."
            );
            push(cwd, &state.target, sha)?;
            state.last_backed_up = Some(sha.to_owned());
            state.pending = None;
            self.save(id, state)
        })();
        let remote = state.target.remote.name.clone();
        let branch = state.target.branch.clone();
        match result {
            Ok(()) => MergeSubmitBackupOutcome::Pushed { remote, branch },
            Err(error) => {
                let error = error.to_string();
                state.pending = Some(MergeSubmitBackupAttempt {
                    sha: sha.to_owned(),
                    error: Some(error.clone()),
                });
                if let Err(error) = self.save(id, state) {
                    eprintln!("Could not save Merge Submit backup state for {id}: {error:#}");
                }
                MergeSubmitBackupOutcome::Failed {
                    remote,
                    branch,
                    error,
                }
            }
        }
    }

    fn project_lock(&self, id: Uuid) -> Arc<Mutex<()>> {
        self.locks.lock().entry(id).or_default().clone()
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("{id}.json"))
    }

    fn load(&self, id: Uuid) -> anyhow::Result<Option<MergeSubmitBackupState>> {
        match fs::read(self.path(id)) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).context("Could not read Merge Submit backup state")
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).context("Could not read Merge Submit backup state"),
        }
    }

    fn save(&self, id: Uuid, state: &MergeSubmitBackupState) -> anyhow::Result<()> {
        (|| -> anyhow::Result<()> {
            fs::create_dir_all(&self.directory)?;
            let path = self.path(id);
            let temporary = path.with_extension("tmp");
            fs::write(&temporary, serde_json::to_vec(state)?)?;
            fs::rename(temporary, path)?;
            Ok(())
        })()
        .context("Could not save Merge Submit backup state")
    }
}

fn git_read(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = crate::command_env::search_path_command("git")
        .current_dir(cwd)
        .args(args)
        .git_read_output()
        .context("Could not inspect Git backup configuration")?;
    ensure!(
        output.status.success(),
        "Could not inspect Git backup configuration"
    );
    String::from_utf8(output.stdout).context("Git backup configuration is not valid UTF-8")
}

fn push_remote(cwd: &Path, name: &str) -> anyhow::Result<MergeSubmitBackupRemote> {
    let urls = git_read(cwd, &["remote", "get-url", "--push", "--all", "--", name])?;
    let mut lines = urls.lines();
    let url = lines
        .next()
        .filter(|url| !url.is_empty())
        .context("The remote has no push URL")?;
    ensure!(lines.next().is_none(), "The remote has multiple push URLs");
    Ok(MergeSubmitBackupRemote {
        name: name.to_owned(),
        destination: display_destination(url)?,
        fingerprint: format!("{:x}", Sha256::digest(url.as_bytes())),
    })
}

fn display_destination(remote: &str) -> anyhow::Result<String> {
    if remote.contains("://") {
        let mut url = url::Url::parse(remote).context("The remote push URL is invalid")?;
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return Ok(url.into());
    }
    // Git also accepts scp-style remotes and filesystem paths.
    if let Some((user_host, path)) = remote.split_once(':')
        && let Some((_, host)) = user_host.rsplit_once('@')
        && !user_host.contains('/')
    {
        return Ok(format!("{host}:{path}"));
    }
    Ok(remote.to_owned())
}

fn confirm_remote(
    cwd: &Path,
    expected: &MergeSubmitBackupRemote,
) -> anyhow::Result<MergeSubmitBackupRemote> {
    push_remote(cwd, &expected.name)
        .ok()
        .filter(|remote| remote.fingerprint == expected.fingerprint)
        .context("The remote push destination changed or is unavailable. Confirm the backup destination again.")
}

fn validate_branch(cwd: &Path, branch: &str) -> anyhow::Result<()> {
    ensure!(
        !branch.starts_with(['-', '.']) && !branch.starts_with("refs/") && !branch.is_empty(),
        "Enter a valid Git branch name."
    );
    git_read(cwd, &["check-ref-format", &format!("refs/heads/{branch}")])
        .map(|_| ())
        .context("Enter a valid Git branch name.")
}

fn push(cwd: &Path, target: &MergeSubmitBackupTarget, sha: &str) -> anyhow::Result<()> {
    validate_branch(cwd, &target.branch)?;
    confirm_remote(cwd, &target.remote)?;
    let output = crate::command_env::search_path_command("git")
        .current_dir(cwd)
        .args([
            "-c",
            &format!("remote.{}.mirror=false", target.remote.name),
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            &target.remote.name,
            &format!("{sha}:refs/heads/{}", target.branch),
        ])
        .env("LC_ALL", "C")
        .git_mutation_output()
        .context("Git could not complete the backup push. Check the remote and retry.")?;
    if output.status.success() {
        return Ok(());
    }
    // Git diagnostics can contain credentials embedded in a push URL.
    // Use fixed messages and inspect only the porcelain rejection reason.
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.lines().any(|line| {
        line.starts_with("!\t")
            && (line.ends_with("(non-fast-forward)") || line.ends_with("(fetch first)"))
    }) {
        bail!("The backup branch has diverged. Check the remote branch before retrying.");
    }
    bail!("Git rejected the backup push. Check connectivity, credentials, and branch permissions.");
}
