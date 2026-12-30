use super::*;
use waku_protocol::git::LandOutcome;
use waku_protocol::landing::SubmittedCommit;

const SUBMISSION_WINDOW_SECS: u64 = 30 * 24 * 60 * 60;

fn qa_branch_override(project: &Project) -> Option<&str> {
    project
        .qa_branch
        .as_deref()
        .filter(|branch| !branch.trim().is_empty())
}

fn submit_qa_branch(project: &Project, default: &str) -> String {
    crate::review::qa_branch_name(qa_branch_override(project).unwrap_or(default))
}

pub(super) fn record_land_outcome(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    task: Option<Uuid>,
    workspace: &Path,
    outcome: &LandOutcome,
) -> bool {
    let record: Option<fn(&mut AgentSession)> = match outcome {
        LandOutcome::Landed { .. } => Some(AgentSession::record_landing),
        LandOutcome::Conflict { .. } => Some(AgentSession::record_land_conflict),
        LandOutcome::AlreadyLanded { .. } => Some(|session| {
            if session.last_work_hit_land_conflict() {
                session.record_landing();
            }
        }),
    };
    let landed = matches!(
        outcome,
        LandOutcome::Landed { .. } | LandOutcome::AlreadyLanded { .. }
    );
    record_task_landing_activity(task_state, task_store, task, workspace, record, landed)
}

fn record_task_landing_activity(
    task_state: &Mutex<PersistedState>,
    task_store: &StateStore,
    task: Option<Uuid>,
    workspace: &Path,
    record: Option<fn(&mut AgentSession)>,
    mark_workspace_landed: bool,
) -> bool {
    let mut changed = false;
    let updates = {
        let mut state = task_state.lock();
        let now = waku_protocol::model::unix_time();
        let PersistedState {
            projects, sessions, ..
        } = &mut *state;
        let local_projects: HashSet<_> = projects
            .iter()
            .filter(|project| project.path == workspace)
            .map(|project| project.id)
            .collect();
        let mut updates = Vec::new();
        for session in sessions {
            let matches_checkout = match session.workspace.path() {
                Some(checkout) => checkout == workspace,
                None => local_projects.contains(&session.project_id),
            };
            if !matches_checkout {
                continue;
            }
            let mut updated = false;
            if let Some(record) = record
                && (task == Some(session.id)
                    || task.is_none() && session.workspace.path().is_some())
            {
                let previous = session.work_activity;
                record(session);
                updated = session.work_activity != previous;
            }
            if mark_workspace_landed && session.landed_at.is_none() {
                session.landed_at = Some(now);
                updated = true;
            }
            if updated {
                changed = true;
                if !session.incognito && (session.has_started() || session.boss_managed) {
                    updates.push((session.id, session.work_activity, session.landed_at));
                }
            }
        }
        updates
    };
    if let Err(error) = task_store.write_landing_activity(&updates) {
        eprintln!("could not save task landing status: {error}");
        let mut state = task_state.lock();
        for (id, _, _) in updates {
            if state.sessions.iter().any(|session| session.id == id) {
                state.mark_session_dirty(id);
            }
        }
    }
    changed
}

fn submission_connection(path: &Path) -> anyhow::Result<rusqlite::Connection> {
    let connection = rusqlite::Connection::open(path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    waku_store::persistence::apply_migrations(&connection)?;
    Ok(connection)
}

fn record_submission(
    connection: &rusqlite::Connection,
    project: &Project,
    task_id: Uuid,
    sha: &str,
) -> anyhow::Result<()> {
    let submitted_at = waku_protocol::model::unix_time();
    let entry = waku_git::git_panel::commit(&project.path, sha)?;
    let web_url = waku_git::git_branch::remote_url(&project.path, "origin")
        .ok()
        .flatten()
        .and_then(|origin| waku_protocol::git::github_remote_base(&origin))
        .map(|base| format!("{base}/commit/{sha}"));
    let commit = SubmittedCommit {
        project_id: project.id,
        project_name: project.display_name(),
        workspace: project.path.clone(),
        task_id: Some(task_id),
        submitted_at,
        sha: entry.sha,
        subject: entry.subject,
        body: entry.body,
        additions: entry.additions,
        deletions: entry.deletions,
        web_url,
    };
    connection.execute(
        "INSERT INTO submitted_commits (project_id, sha, submitted_at, data)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (project_id, sha) DO UPDATE
         SET submitted_at = excluded.submitted_at, data = excluded.data",
        rusqlite::params![
            project.id.to_string(),
            sha,
            submitted_at,
            serde_json::to_string(&commit)?
        ],
    )?;
    Ok(())
}

impl WakuBackend {
    pub(super) fn save_landing_receipt(
        &self,
        session_id: Uuid,
        history_generation: u64,
        receipt: crate::model::Message,
        settled: bool,
    ) -> anyhow::Result<()> {
        use crate::model::{Message, MessageRole, TranscriptNotice};
        anyhow::ensure!(
            !receipt.id.is_nil()
                && receipt.role == MessageRole::System
                && receipt.turn_id.is_none()
                && (receipt.notice.is_none()
                    || matches!(receipt.notice, Some(TranscriptNotice::Landed { .. }))),
            "invalid landing receipt"
        );
        let mut state = self.task_state.lock();
        let mut stored = None;
        let batch = loop {
            let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
            else {
                return Ok(());
            };
            if session.history_generation != history_generation {
                return Ok(());
            }
            if !session.detail_loaded {
                if let Some(detail) = stored.take() {
                    crate::persistence::apply_session_detail(session, detail);
                } else {
                    drop(state);
                    stored = self
                        .task_store
                        .load_session_detail(session_id)?
                        .filter(|detail| detail.history_generation == history_generation);
                    if stored.is_none() {
                        return Ok(());
                    }
                    state = self.task_state.lock();
                    continue;
                }
            }
            if let Some(message) = session
                .messages
                .iter_mut()
                .find(|message| message.id == receipt.id)
            {
                if !settled
                    || message.role != MessageRole::System
                    || message.turn_id.is_some()
                    || message.notice.is_some()
                {
                    return Ok(());
                }
                message.content = receipt.content;
                message.notice = receipt.notice;
            } else if settled {
                // A stale completion cannot bring back a removed receipt.
                return Ok(());
            } else {
                let mut message = Message::new(MessageRole::System, receipt.content);
                message.id = receipt.id;
                message.created_at = receipt.created_at;
                message.notice = receipt.notice;
                session.messages.push(message);
            }
            if session.incognito || !session.has_started() {
                return Ok(());
            }
            break self.task_store.landing_receipt_batch(session);
        };
        drop(state);
        if let Err(error) = self.task_store.write_landing_receipt_batch(batch) {
            let mut state = self.task_state.lock();
            if state
                .sessions
                .iter()
                .any(|session| session.id == session_id)
            {
                state.mark_session_dirty(session_id);
            }
            return Err(error.into());
        }
        Ok(())
    }

    /// Replay the hub's task-state broadcast after a daemon-side catalog
    /// mutation so attached clients re-read the rows. No-op until `serve`
    /// installs the notifier.
    pub(super) fn notify_task_state(&self) {
        if let Some(notifier) = self.task_notifier.lock().clone() {
            notifier();
        }
    }

    /// The configured QA branch for the repository `cwd` belongs to — the
    /// owning registered project's override when set, else the
    /// daemon-global `qa_branch` setting. Returns the raw configured
    /// string; callers run it through `qa_branch_name`/`qa_branch_checked`.
    pub(super) fn project_qa_branch(&self, cwd: &Path) -> String {
        let state = self.task_state.lock();
        project_for_path(&state.projects, cwd)
            .and_then(|project| project.qa_branch.clone())
            .filter(|branch| !branch.trim().is_empty())
            .unwrap_or_else(|| self.settings.get().qa_branch)
    }

    pub(super) fn merge_submit_backup_project(
        &self,
        id: Uuid,
    ) -> anyhow::Result<(Project, String)> {
        let project = self
            .task_state
            .lock()
            .projects
            .iter()
            .find(|project| project.id == id && !project.is_projectless() && !project.temporary)
            .cloned()
            .context("Merge Submit backup requires a registered project")?;
        let qa = submit_qa_branch(&project, &self.settings.get().qa_branch);
        Ok((project, qa))
    }

    pub(super) fn agent_merge_submit(
        &self,
        owner: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload> {
        let owner = owner.context("merge submit requires an employee task credential")?;
        let (worktree, project, base_branch, employee_submission) = {
            let state = self.task_state.lock();
            let session = state
                .sessions
                .iter()
                .find(|session| session.id == owner)
                .ok_or_else(|| anyhow!("employee task is missing"))?;
            let SessionWorkspace::Worktree {
                path,
                base_branch,
                adopted_by: None,
                ..
            } = &session.workspace
            else {
                bail!("merge submit requires this employee's daemon-managed worktree");
            };
            let project = state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)
                .cloned()
                .ok_or_else(|| anyhow!("employee project is missing"))?;
            let employee_submission = session.boss_managed && !session.is_planning();
            (
                path.clone(),
                project,
                base_branch.clone(),
                employee_submission,
            )
        };
        anyhow::ensure!(
            project.submissions_enabled,
            "submissions not enabled for this project — the boss opts a project in with the setProjectSubmissions operation"
        );
        if !crate::worktree::is_worktree_of(&project.path, &worktree) {
            bail!("employee worktree is no longer linked to its recorded project");
        }

        let branch = waku_vcs::qa_checks::configured(&project.path)?
            .map(|b| b.pending)
            .unwrap_or_else(|| submit_qa_branch(&project, &self.settings.get().qa_branch));
        let connection = employee_submission
            .then(|| submission_connection(self.task_store.path()))
            .transpose()?;
        let recorded_project = project.clone();
        let recorded_workspace = worktree.clone();
        let task_state = self.task_state.clone();
        let task_store = self.task_store.clone();
        let notifier = self.task_notifier.lock().clone();
        let settings = self.settings.clone();
        let backups = self.merge_submit_backups.clone();
        let submitted_branch = branch.clone();
        let boss = self.boss.clone();
        if let Some(employee) = boss.employee(owner) {
            anyhow::ensure!(
                employee.work_goal != waku_protocol::boss::EmployeeGoal::Assistant
                    && employee.assignment_kind
                        != waku_protocol::boss::PlanAssignmentKind::Research,
                "Read-only employees cannot submit changes"
            );
            if self.verify_employee_launches() {
                let ticket = employee
                    .ticket
                    .as_ref()
                    .context("No verified employee ticket")?;
                let (cwd, _, _) = self.check_employee_workspace(owner, ticket)?;
                anyhow::ensure!(
                    cwd == worktree,
                    "Employee worktree changed during submission"
                );
            }
            self.record_employee_commit(&employee);
        }
        let (sha, backup, cleanup_warning) = crate::agent_merge::submit_for_owner(
            &project.path,
            &worktree,
            base_branch.as_deref(),
            &branch,
            qa_branch_override(&project).is_none(),
            Some(owner),
            move |sha, landed| {
                if employee_submission
                    && landed
                    && boss
                        .update_employee_ticket(owner, |ticket| {
                            if let Some(entry) = ticket
                                .checks
                                .iter_mut()
                                .rev()
                                .find_map(|check| check.verified.as_mut())
                            {
                                entry.submitted = Some(sha.to_owned());
                                entry.landed = Some(sha.to_owned());
                            }
                        })
                        .is_err()
                {
                    eprintln!("QA landed but the employee admission record could not be updated");
                }
                if landed
                    && record_task_landing_activity(
                        &task_state,
                        &task_store,
                        Some(owner),
                        &recorded_workspace,
                        Some(AgentSession::record_landing),
                        false,
                    )
                    && let Some(notifier) = notifier
                {
                    notifier();
                }
                if landed && let Some(connection) = connection {
                    record_submission(&connection, &recorded_project, owner, sha).with_context(
                        || {
                            format!(
                                "commit {sha} landed, but its submission record could not be saved"
                            )
                        },
                    )?;
                }
                Ok(backups.after_submit(
                    recorded_project.id,
                    &recorded_project.path,
                    sha,
                    &submitted_branch,
                    || {
                        let project = task_state
                            .lock()
                            .projects
                            .iter()
                            .find(|project| {
                                project.id == recorded_project.id
                                    && project.path == recorded_project.path
                                    && project.submissions_enabled
                            })
                            .cloned()?;
                        Some(submit_qa_branch(&project, &settings.get().qa_branch))
                    },
                ))
            },
        )?;
        Ok(ResponsePayload::AgentMergeSubmitted {
            sha,
            backup,
            cleanup_warning,
        })
    }

    pub(super) fn list_submitted_commits(&self) -> anyhow::Result<ResponsePayload> {
        let connection = submission_connection(self.task_store.path())?;
        let mut statement = connection.prepare_cached(
            "SELECT data FROM submitted_commits WHERE submitted_at >= ?1 AND submitted_at <= ?2
             ORDER BY submitted_at DESC, rowid DESC",
        )?;
        let now = waku_protocol::model::unix_time();
        let records = statement
            .query_map([now.saturating_sub(SUBMISSION_WINDOW_SECS), now], |row| {
                row.get::<_, String>(0)
            })?;
        let mut commits = Vec::new();
        for record in records {
            commits.push(serde_json::from_str::<SubmittedCommit>(&record?)?);
        }
        let state = self.task_state.lock();
        let projects: HashMap<_, _> = state
            .projects
            .iter()
            .map(|project| (project.id, project))
            .collect();
        let tasks: HashSet<_> = state.sessions.iter().map(|session| session.id).collect();
        for commit in &mut commits {
            commit.task_id = commit.task_id.filter(|id| tasks.contains(id));
            if let Some(project) = projects.get(&commit.project_id) {
                commit.workspace.clone_from(&project.path);
                commit.project_name = project.display_name();
            }
        }
        Ok(ResponsePayload::SubmittedCommits { commits })
    }

    /// Refresh a friend's name on their delivered sessions — called when
    /// a nickname changes so the sidebar row keeps showing the name the
    /// user knows them by. Deliveries do the same inline.
    pub(super) fn rename_friend_sessions(&self, node_id: &str) -> anyhow::Result<()> {
        let name = self
            .share
            .state()
            .friends
            .iter()
            .find(|friend| friend.node_id == node_id)
            .map(|friend| {
                friend
                    .nickname
                    .clone()
                    .filter(|nickname| !nickname.is_empty())
                    .unwrap_or_else(|| friend.name.clone())
            });
        let Some(name) = name else {
            return Ok(());
        };
        let mut state = self.task_state.lock();
        if rename_friend_sessions(&mut state, node_id, &name) {
            self.task_store.save(&mut state)?;
        }
        Ok(())
    }

    /// A review op moved `refs/notes/qa`, the QA branch, or the base
    /// branch on a shared origin — tell friends sharing it and bump review
    /// surfaces locally. Best-effort: no notices go out without an
    /// `origin`.
    pub(super) fn notify_review_moved(
        &self,
        cwd: &Path,
        review_move: ReviewMove,
        result: &WorkspaceResult,
    ) {
        let Ok(Some(origin_url)) = crate::git_branch::remote_url(cwd, "origin") else {
            return;
        };
        match review_move {
            ReviewMove::Approved => {
                self.share.notify_refs(
                    origin_url.clone(),
                    vec![crate::review::NOTES_REF.to_owned()],
                );
            }
            ReviewMove::Rejected => {
                self.share.notify_refs(
                    origin_url.clone(),
                    vec![crate::review::NOTES_REF.to_owned()],
                );
                self.share.notify_push(
                    origin_url.clone(),
                    vec![crate::review::qa_branch_name(&self.project_qa_branch(cwd))],
                );
            }
            ReviewMove::Promoted => {
                let base = match result {
                    WorkspaceResult::ReviewQueue { queue: Some(queue) } => {
                        queue.base_branch.clone()
                    }
                    _ => None,
                };
                self.share.notify_push(
                    origin_url.clone(),
                    vec![base.unwrap_or_else(|| "main".to_owned())],
                );
            }
        }
        self.share.review_changed(origin_url);
    }
}
