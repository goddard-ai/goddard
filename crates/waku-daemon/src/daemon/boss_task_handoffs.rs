use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use waku_git::git_commit::{git_optional_stdout, git_stdout};
use waku_protocol::{
    boss::{BossDeliverable, BossTaskHandoff},
    model::SessionWorkspace,
};

use super::WakuBackend;

impl WakuBackend {
    pub(super) fn boss_task_handoffs(&self) -> Vec<BossTaskHandoff> {
        self.boss_task_handoff_rows(None)
    }

    pub(super) fn boss_task_handoff_rows(&self, only: Option<uuid::Uuid>) -> Vec<BossTaskHandoff> {
        let boss = self.boss.document();
        let settings = self.settings.get();
        let candidates: Vec<_> = {
            let state = self.task_state.lock();
            let sessions: HashMap<_, _> = state
                .sessions
                .iter()
                .map(|session| (session.id, session))
                .collect();
            let projects: HashMap<_, _> = state
                .projects
                .iter()
                .map(|project| (project.id, project))
                .collect();
            boss.employees
                .iter()
                .chain(boss.retired_employees.iter())
                .filter_map(|employee| {
                    if !employee.expired() || only.is_some_and(|id| id != employee.session_id) {
                        return None;
                    }
                    let session = sessions.get(&employee.session_id)?;
                    // Shared or borrowed checkouts can contain work from other
                    // tasks and the user. They cannot establish ownership.
                    let SessionWorkspace::Worktree {
                        path,
                        base_branch,
                        adopted_by: None,
                        borrowed: false,
                        ..
                    } = &session.workspace
                    else {
                        return None;
                    };
                    let project = projects.get(&session.project_id)?;
                    let configured = project
                        .qa_branch
                        .as_deref()
                        .filter(|branch| !branch.trim().is_empty())
                        .unwrap_or(&settings.qa_branch);
                    let row = BossTaskHandoff {
                        session_id: employee.session_id,
                        project_id: project.id,
                        project_name: project.name.clone(),
                        job_title: if employee.job_title.is_empty() {
                            session.title.clone()
                        } else {
                            employee.job_title.clone()
                        },
                        outcome: employee
                            .assignment
                            .as_ref()
                            .and_then(|assignment| {
                                boss.outcomes
                                    .iter()
                                    .find(|outcome| outcome.id == assignment.outcome_id)
                            })
                            .map(|outcome| outcome.outcome.clone()),
                        stopped_at: employee
                            .expired_at
                            .or(employee.created_at)
                            .unwrap_or_default(),
                        workspace_unavailable: false,
                    };
                    Some((
                        row,
                        path.clone(),
                        project.path.clone(),
                        base_branch.clone(),
                        crate::review::qa_branch_name(configured),
                    ))
                })
                .collect()
        };
        let mut rows: Vec<_> = candidates
            .into_iter()
            .filter_map(|(mut row, path, project, base, qa)| {
                match pending_work(&path, &project, base.as_deref(), &qa, &boss.deliverables) {
                    Ok(false) => None,
                    Ok(true) => Some((row, path)),
                    Err(_) => {
                        row.workspace_unavailable = true;
                        Some((row, path))
                    }
                }
            })
            .collect();

        // Running or adopted while the Git reads were in flight. Never
        // attribute the new owner's changes to the previous employee.
        let latest = self.boss.document();
        let settled: HashMap<_, _> = latest
            .employees
            .iter()
            .chain(latest.retired_employees.iter())
            .filter(|employee| employee.expired())
            .map(|employee| {
                (
                    employee.session_id,
                    employee
                        .expired_at
                        .or(employee.created_at)
                        .unwrap_or_default(),
                )
            })
            .collect();
        {
            let state = self.task_state.lock();
            let owned: HashMap<_, _> = state
                .sessions
                .iter()
                .filter_map(|session| {
                    let SessionWorkspace::Worktree {
                        path,
                        adopted_by: None,
                        borrowed: false,
                        ..
                    } = &session.workspace
                    else {
                        return None;
                    };
                    Some((session.id, path))
                })
                .collect();
            rows.retain(|(row, path)| {
                settled.get(&row.session_id) == Some(&row.stopped_at)
                    && owned
                        .get(&row.session_id)
                        .is_some_and(|current| *current == path)
            });
        }
        let mut rows: Vec<_> = rows.into_iter().map(|(row, _)| row).collect();
        rows.sort_unstable_by_key(|row| {
            (
                row.workspace_unavailable,
                std::cmp::Reverse(row.stopped_at),
                row.session_id,
            )
        });
        rows
    }
}

fn pending_work(
    path: &Path,
    project: &Path,
    base: Option<&str>,
    qa: &str,
    deliverables: &[BossDeliverable],
) -> anyhow::Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    anyhow::ensure!(
        crate::worktree::is_worktree_of(project, path),
        "checkout ownership changed"
    );
    let root = PathBuf::from(git_stdout(path, &["rev-parse", "--show-toplevel"])?);
    let status = git_stdout(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "--no-renames",
            "--untracked-files=all",
            "-z",
        ],
    )?;
    let mut changes: HashSet<_> = status
        .split_terminator('\0')
        .filter_map(|entry| entry.get(3..))
        .map(PathBuf::from)
        .collect();

    let head = git_stdout(&root, &["rev-parse", "--verify", "HEAD"])?;
    let qa_ref = format!("refs/heads/{qa}");
    let mut integrated = Vec::new();
    for reference in base.into_iter().chain(std::iter::once(qa_ref.as_str())) {
        let reference = format!("{reference}^{{commit}}");
        // The recorded base may be a branch, a remote ref, a SHA or the
        // project's HEAD. Resolve it in the project, never the employee's
        // checkout where HEAD would mean their unsubmitted revision.
        if let Some(revision) = git_optional_stdout(
            project,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &reference,
            ],
        )? && !integrated.contains(&revision)
        {
            integrated.push(revision);
        }
    }
    // An ancestor of either known destination is already handed off.
    anyhow::ensure!(
        !integrated.is_empty(),
        "checkout integration branch is unavailable"
    );
    let mut args = vec!["rev-list", "--max-count=1", head.as_str(), "--not"];
    args.extend(integrated.iter().map(String::as_str));
    if !git_stdout(&root, &args)?.is_empty() {
        // Use the nearest known fork, so changes inherited from the worktree's
        // starting branch do not get counted as part of the employee's job.
        let mut forks = Vec::new();
        for revision in &integrated {
            if let Some(fork) = git_optional_stdout(&root, &["merge-base", &head, revision])? {
                forks.push(fork);
            }
        }
        anyhow::ensure!(
            !forks.is_empty(),
            "checkout has no common ancestor with the integration branches"
        );
        let mut args = vec!["merge-base", "--independent"];
        args.extend(forks.iter().map(String::as_str));
        let fork = git_stdout(&root, &args).context("find the employee checkout fork")?;
        // A path covered by any independent fork may still differ from the
        // others. Comparing each keeps the conservative result on crisscrossed histories.
        for revision in fork.lines() {
            // Git can recognize the same patch after the destination was
            // rebased. A missing or changed patch remains outstanding.
            let mut equivalent = false;
            for destination in &integrated {
                let patches = git_stdout(&root, &["cherry", destination, &head, revision])?;
                equivalent |=
                    !patches.is_empty() && patches.lines().all(|line| line.starts_with("- "));
            }
            if equivalent {
                continue;
            }
            collect_paths(
                &mut changes,
                &git_stdout(
                    &root,
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-renames",
                        "--name-only",
                        "-z",
                        revision,
                        &head,
                    ],
                )?,
            );
        }
    }
    Ok(changes.iter().any(|relative| {
        !deliverables
            .iter()
            .any(|deliverable| deliverable_covers(&root.join(relative), deliverable))
    }))
}

fn collect_paths(paths: &mut HashSet<PathBuf>, output: &str) {
    paths.extend(
        output
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    );
}

fn deliverable_covers(path: &Path, deliverable: &BossDeliverable) -> bool {
    let source = Path::new(
        deliverable
            .source_path
            .as_deref()
            .unwrap_or(&deliverable.path),
    );
    let Ok(relative) = path.strip_prefix(source) else {
        return false;
    };
    let published = Path::new(&deliverable.path);
    let snapshot = if relative.as_os_str().is_empty() {
        published.to_owned()
    } else if deliverable.directory {
        published.join(relative)
    } else {
        return false;
    };
    same_file_contents(path, &snapshot).unwrap_or(false)
}

fn same_file_contents(source: &Path, snapshot: &Path) -> std::io::Result<bool> {
    let source_meta = fs::symlink_metadata(source)?;
    let snapshot_meta = fs::symlink_metadata(snapshot)?;
    if !source_meta.is_file()
        || !snapshot_meta.is_file()
        || source_meta.len() != snapshot_meta.len()
    {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if (source_meta.permissions().mode() ^ snapshot_meta.permissions().mode()) & 0o111 != 0 {
            return Ok(false);
        }
    }
    if source == snapshot {
        return Ok(true);
    }
    let mut source = BufReader::new(File::open(source)?);
    let mut snapshot = BufReader::new(File::open(snapshot)?);
    loop {
        let left = source.fill_buf()?;
        let right = snapshot.fill_buf()?;
        let len = left.len().min(right.len());
        if len == 0 || left[..len] != right[..len] {
            return Ok(left.is_empty() && right.is_empty());
        }
        source.consume(len);
        snapshot.consume(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn handoff_tracks_only_outstanding_changes() {
        let directory =
            Repo(std::env::temp_dir().join(format!("handoff-{}", uuid::Uuid::new_v4())));
        let project = directory.0.join("project");
        let employee = directory.0.join("employee");
        fs::create_dir_all(&project).unwrap();
        let git = |cwd: &Path, arguments: &[&str]| git_stdout(cwd, arguments).unwrap();
        git(&project, &["init", "--initial-branch=base"]);
        git(&project, &["config", "user.name", "Test"]);
        git(&project, &["config", "user.email", "test@example.invalid"]);
        git(&project, &["commit", "--allow-empty", "-m", "Base"]);
        git(&project, &["switch", "-c", "qa"]);
        git(
            &project,
            &[
                "worktree",
                "add",
                "--detach",
                employee.to_str().unwrap(),
                "base",
            ],
        );
        let pending = |deliverables: &[BossDeliverable]| {
            pending_work(&employee, &project, Some("base"), "qa", deliverables).unwrap()
        };
        assert!(!pending(&[]));

        let source = employee.join("result.txt");
        fs::write(&source, "original").unwrap();
        assert!(pending(&[]), "untracked employee output is outstanding");

        let snapshot = directory.0.join("snapshot.txt");
        fs::copy(&source, &snapshot).unwrap();
        let deliverable = BossDeliverable {
            id: uuid::Uuid::new_v4(),
            name: "result".into(),
            path: snapshot.to_string_lossy().into_owned(),
            source_path: Some(
                dunce::canonicalize(&source)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            ),
            directory: false,
            created_at: 0,
            updated_at: 0,
            pinned_at: None,
            dormant_at: None,
            archived_at: None,
            viewed_at: None,
            plan_id: None,
        };
        assert!(!pending(std::slice::from_ref(&deliverable)));
        fs::write(&source, "new work").unwrap();
        assert!(
            pending(std::slice::from_ref(&deliverable)),
            "a stale snapshot does not cover newer work"
        );

        git(&employee, &["add", "result.txt"]);
        git(&employee, &["commit", "-m", "Employee output"]);
        assert!(pending(&[]), "local commits count even without a remote");

        crate::agent_merge::submit(&project, &employee, Some("base"), "qa").unwrap();
        assert!(!pending(&[]), "the submitted revision is reachable from QA");
        fs::write(&source, "another edit").unwrap();
        assert!(pending(&[]), "a prior submission does not cover new work");
    }
}
