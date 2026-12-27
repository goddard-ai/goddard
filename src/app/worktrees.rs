use super::*;
use crate::ui::style::{DesktopStyle, TextRole};
use futures::{StreamExt, stream::FuturesUnordered};

#[derive(Debug, PartialEq, Eq)]
enum WorkspaceTerminalCleanup {
    Detach(Uuid),
    Close(Uuid),
}

fn workspace_terminal_cleanup(
    records: &HashMap<Uuid, TerminalRecord>,
    session_id: Uuid,
    workspace_path: &Path,
) -> Vec<WorkspaceTerminalCleanup> {
    let anchors = records
        .iter()
        .filter(|(_, record)| {
            record.session == Some(session_id)
                || record
                    .working_directory
                    .as_ref()
                    .is_some_and(|dir| dir.starts_with(workspace_path))
        })
        .map(|(id, record)| record.pane_of.unwrap_or(*id))
        .collect::<HashSet<_>>();
    anchors
        .into_iter()
        .filter_map(|id| {
            let record = records.get(&id)?;
            if record.pinned {
                // Already detached groups need no further surface changes.
                record.session.map(|_| WorkspaceTerminalCleanup::Detach(id))
            } else {
                Some(WorkspaceTerminalCleanup::Close(id))
            }
        })
        .collect()
}

/// Keyboard-navigable rows in the composer worktree picker.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum WorktreePickerAction {
    /// The draft's existing worktree. It leads the list so a bare `enter`
    /// keeps the current choice, matching the branch picker's pinning.
    Current {
        name: String,
    },
    /// Bind the draft to the project's ordinary checkout.
    Local,
    BrowseExisting,
    Existing {
        path: PathBuf,
        name: String,
        branch: Option<String>,
    },
    /// Move a task already bound to the ordinary checkout into a new
    /// worktree carrying the checkout's state.
    Move,
    /// Create a detached worktree at the given base ref — `None` resolves
    /// the repository's default branch on the daemon.
    Create {
        base_ref: Option<String>,
    },
}

/// The "New worktree" rows: fork from the checkout's current ref, then the
/// repository's default branch, then the base the draft remembered — each
/// only while it names a ref no earlier row already offered. A checkout
/// sitting on the default branch would otherwise show "From main" twice.
pub(super) fn worktree_picker_create_actions(
    workspace: &SessionWorkspace,
    current_ref: &str,
    default_ref: Option<&str>,
) -> Vec<WorktreePickerAction> {
    let mut actions = vec![WorktreePickerAction::Create {
        base_ref: Some(current_ref.to_owned()),
    }];
    if default_ref != Some(current_ref) {
        actions.push(WorktreePickerAction::Create {
            base_ref: default_ref.map(str::to_owned),
        });
    }
    if let SessionWorkspace::NewWorktree {
        base_branch: Some(base),
    } = workspace
        && Some(base.as_str()) != default_ref
        && base != current_ref
    {
        actions.push(WorktreePickerAction::Create {
            base_ref: Some(base.clone()),
        });
    }
    actions
}

/// Whether the branch picker chooses a base ref rather than a checkout: a
/// planned worktree, or an unstarted draft's eagerly created one. A draft
/// worktree's HEAD is detached, so no branch is ever taken — picking one
/// re-points it in place, and branches other worktrees own stay selectable.
pub(super) fn workspace_picks_base(
    workspace: &SessionWorkspace,
    session: Option<&AgentSession>,
) -> bool {
    match workspace {
        SessionWorkspace::NewWorktree { .. } => true,
        SessionWorkspace::Worktree { borrowed, .. } => {
            !*borrowed && session.is_some_and(|session| !session.has_started())
        }
        SessionWorkspace::Local => false,
    }
}

impl Waku {
    pub(super) fn show_workspace_recovery_notice(&mut self, session_id: Uuid) {
        self.show_toast_with_tone(
            tr!("session.workspace_recovery_needed"),
            ToastTone::Alert,
            Some(ToastAction {
                label: tr!("session.recover_workspace").into(),
                kind: ToastActionKind::RecoverWorkspace(session_id),
            }),
        );
    }

    pub(super) fn recover_workspace_dialog(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let answer = self.window_handle.update(cx, |_, window, cx| {
            window.prompt(
                gpui::PromptLevel::Warning,
                &tr!("session.recover_workspace"),
                Some(&tr!("session.workspace_recovery_detail")),
                &[
                    gpui::PromptButton::cancel(tr!("common.cancel")),
                    gpui::PromptButton::ok(tr!("session.locate_worktree")),
                    gpui::PromptButton::ok(tr!("session.restore_task_workspace")),
                ],
                cx,
            )
        });
        let Ok(answer) = answer else { return };
        cx.spawn(async move |this, cx| {
            let choice = answer.await.ok().map(prompt_answer_index);
            let _ = this.update(cx, |this, cx| match choice {
                Some(1) => this.choose_recovery_worktree(session_id, cx),
                Some(2) => this.repair_task_workspace(session_id, None, true, cx),
                _ => {}
            });
        })
        .detach();
    }

    // List on the daemon host so recovery also works for SSH projects.
    fn choose_recovery_worktree(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let Some(session) = self.state.sessions.iter().find(|s| s.id == session_id) else {
            return;
        };
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|p| p.id == session.project_id)
        else {
            return;
        };
        let cwd = project.path.clone();
        let Some(client) = self.workspace_client_for_session(session_id) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(waku_client::WorkspaceOperation::ListWorktrees {
                        cwd,
                        skip_status: true,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(waku_client::WorkspaceResult::RepoWorktrees {
                    entries: Some(entries),
                }) if !entries.is_empty() => {
                    let paths: Vec<_> = entries.into_iter().map(|entry| entry.path).collect();
                    this.choose_recovery_worktree_page(session_id, paths, 0, cx);
                }
                _ => this.show_workspace_recovery_notice(session_id),
            });
        })
        .detach();
    }

    // Keep native prompts bounded even in repositories with many worktrees.
    fn choose_recovery_worktree_page(
        &mut self,
        session_id: Uuid,
        paths: Vec<PathBuf>,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        let end = (offset + 3).min(paths.len());
        let mut buttons = vec![gpui::PromptButton::cancel(tr!("common.cancel"))];
        for path in &paths[offset..end] {
            buttons.push(gpui::PromptButton::ok(existing_worktree_name(path)));
        }
        if paths.len() > 3 {
            buttons.push(gpui::PromptButton::ok(tr!(
                "session.more_recovery_worktrees"
            )));
        }
        let detail = paths[offset..end]
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let answer = self.window_handle.update(cx, |_, window, cx| {
            window.prompt(
                gpui::PromptLevel::Info,
                &tr!("session.locate_worktree"),
                Some(&detail),
                &buttons,
                cx,
            )
        });
        let Ok(answer) = answer else { return };
        cx.spawn(async move |this, cx| {
            if let Some(index) = answer.await.ok().map(prompt_answer_index) {
                let _ = this.update(cx, |this, cx| {
                    if index > 0 && index <= end - offset {
                        this.repair_task_workspace(
                            session_id,
                            Some(paths[offset + index - 1].clone()),
                            false,
                            cx,
                        );
                    } else if index > 0 {
                        let next = if end == paths.len() { 0 } else { end };
                        this.choose_recovery_worktree_page(session_id, paths, next, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn repair_task_workspace(
        &mut self,
        session_id: Uuid,
        path: Option<PathBuf>,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.state.sessions.iter().find(|s| s.id == session_id) else {
            return;
        };
        if session.is_busy() || self.submission_preparations.contains(&session_id) {
            return;
        }
        let Some(client) = self.workspace_client_for_session(session_id) else {
            return;
        };
        // Serialize repair with submissions and other workspace moves.
        if !self.worktree_move_pending.insert(session_id) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(waku_client::WorkspaceOperation::RecoverTaskWorkspace {
                        session_id,
                        path,
                        restore,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.worktree_move_pending.remove(&session_id);
                match result {
                    Ok(waku_client::WorkspaceResult::TaskWorkspace {
                        workspace: Some(workspace),
                    }) => {
                        this.reset_session_runtime(session_id);
                        let recovered_path = workspace.path().map(Path::to_path_buf).or_else(|| {
                            let session = this.state.sessions.iter().find(|s| s.id == session_id)?;
                            this.state.projects.iter().find(|p| p.id == session.project_id).map(|p| p.path.clone())
                        });
                        if let Some(session) = this.state.session_mut(session_id) {
                            session.workspace = workspace;
                            if let Some(path) = recovered_path {
                                let notice = format!("The task workspace has been recovered. Your working directory for this turn is {}. Inspect current files before continuing; paths from earlier turns may point to an older checkout.", path.display());
                                session.pending_provider_context = Some(match session.pending_provider_context.take() {
                                    Some(context) => format!("{context}\n\n{notice}"),
                                    None => notice,
                                });
                            }
                        }
                        this.save();
                        if this.state.selected_session == Some(session_id) {
                            this.invalidate_workspace_queries(cx);
                            this.reload_clean_right_panel_file_editors(cx);
                            this.ensure_right_panel_terminals(cx);
                            this.sync_git_panel_workspace(cx);
                        }
                        this.show_success_toast(tr!("session.workspace_recovered"));
                        this.drain_queued_message(session_id, cx);
                    }
                    Err(error) => this.show_toast_with_tone(
                        tr!(
                            "session.workspace_recovery_failed",
                            error = error.to_string()
                        ),
                        ToastTone::Alert,
                        Some(ToastAction {
                            label: tr!("session.recover_workspace").into(),
                            kind: ToastActionKind::RecoverWorkspace(session_id),
                        }),
                    ),
                    _ => this.show_workspace_recovery_notice(session_id),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Create the draft's worktree now — at selection time rather than first
    /// submit — named by the user and detached at `base_ref`. The daemon call
    /// runs on the background executor; the draft binds the result when it
    /// lands. Takes an explicit session — the Big Picture workspace subject
    /// is not necessarily the selection underneath.
    pub(super) fn create_workspace_worktree_for(
        &mut self,
        session_id: Uuid,
        name: Option<String>,
        base_ref: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if session.has_started() || session.is_busy() || self.worktree_creation_pending {
            return;
        }
        let project_id = session.project_id;
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .cloned()
        else {
            return;
        };
        if project.is_projectless() {
            return;
        }
        // Creating another worktree replaces the draft's current one.
        let replaced = match &session.workspace {
            SessionWorkspace::Worktree { path, .. } if !session.workspace.is_borrowed() => {
                Some(path.clone())
            }
            _ => None,
        };
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        self.worktree_creation_pending = true;
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::WorktreeNew,
        );
        let sync_default_branch = self.state.new_worktree_sync_default_branch;
        let sync_branches = self.state.new_worktree_sync_branches.clone();
        cx.notify();
        cx.spawn(async move |waku, cx| {
            let base_branch = base_ref.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::CreateWorktree {
                        project_path: project.path,
                        name,
                        base_ref,
                        sync_default_branch,
                        sync_branches,
                    })? {
                        waku_client::WorkspaceResult::WorktreeCreated { worktree } => Ok(worktree),
                        _ => anyhow::bail!("the daemon returned an invalid worktree response"),
                    }
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.worktree_creation_pending = false;
                match result {
                    Ok(created) => {
                        // The draft may have submitted or been deleted while
                        // the daemon worked; only a still-unstarted session
                        // binds the worktree, and anything else leaves it for
                        // removal.
                        let applied = waku.state.session_mut(session_id).is_some_and(|session| {
                            if session.has_started() || session.project_id != project_id {
                                return false;
                            }
                            session.workspace = SessionWorkspace::Worktree {
                                path: created.path.clone(),
                                name: created.name,
                                branch: None,
                                base_branch: base_branch.clone(),
                                adopted_by: None,
                                borrowed: false,
                            };
                            true
                        });
                        if !applied {
                            waku.remove_draft_worktree(created.path, cx);
                        } else {
                            if let Some(path) = replaced {
                                waku.remove_draft_worktree(path, cx);
                            }
                            waku.invalidate_workspace_queries(cx);
                            // A terminal opened while creation was in flight
                            // still points at the local checkout; the bound
                            // worktree is its cwd now.
                            if waku.state.selected_session == Some(session_id) {
                                waku.ensure_right_panel_terminals(cx);
                                waku.sync_git_panel_workspace(cx);
                            }
                            if created.lfs_skipped {
                                waku.show_toast(tr!("session.worktree_lfs_skipped"));
                            }
                            waku.save();
                        }
                    }
                    Err(error) => {
                        waku.show_toast(tr!("errors.create_worktree", error = error.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Best-effort cleanup of an eagerly created worktree its draft no longer
    /// uses — switched back to Local, replaced, or deleted before its first
    /// submit. Git refuses to remove a dirty worktree, so this cannot destroy
    /// work.
    pub(super) fn remove_draft_worktree(&self, path: PathBuf, cx: &mut Context<Self>) {
        // Another draft can have selected this checkout from Existing worktree.
        if self
            .state
            .sessions
            .iter()
            .any(|session| session.workspace.path() == Some(path.as_path()))
        {
            return;
        }
        let Some(workspace) = self.workspace_client_for_path(&path) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = workspace.request(waku_client::WorkspaceOperation::RemoveWorktree {
                    path,
                    force: false,
                });
            })
            .detach();
    }

    /// Whether a task can move into a worktree right now: bound to the
    /// project's ordinary checkout, idle, backed by a real project whose
    /// checkout the probe hasn't proved holds no repository, and not
    /// already moving. A move during a turn could split one turn's files
    /// across two directories, so busy tasks wait.
    pub(super) fn can_move_session_to_worktree(&self, session_id: Uuid) -> bool {
        if self.duo.session_id() == Some(session_id) {
            return false;
        }
        if self
            .boss_ui
            .states
            .values()
            .any(|state| state.session_id == Some(session_id))
        {
            return false;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return false;
        };
        session.workspace.is_local()
            && !session.is_busy()
            && !self.worktree_move_pending.contains(&session_id)
            && self.state.projects.iter().any(|project| {
                project.id == session.project_id
                    && !project.is_projectless()
                    && !self.workspace_path_confirmed_non_git(&project.path)
            })
    }

    /// Drop unstarted drafts planning a worktree in `path` back to the local
    /// checkout — a branch probe just proved `path` holds no Git repository,
    /// so the worktree could never materialize and first submit would fail.
    /// `owner` is the daemon the probe ran on: only its sessions apply (a
    /// remote project's path can spell the same string on another host).
    /// Returns whether anything changed.
    pub(super) fn downgrade_gitless_worktree_drafts(
        &mut self,
        path: &std::path::Path,
        owner: waku_client::DaemonKey,
    ) -> bool {
        let downgraded: Vec<Uuid> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                !session.has_started()
                    && !session.is_busy()
                    && matches!(session.workspace, SessionWorkspace::NewWorktree { .. })
                    && self.daemons.session_owner(session.id) == owner
                    && self
                        .state
                        .projects
                        .iter()
                        .any(|project| project.id == session.project_id && project.path == path)
            })
            .map(|session| session.id)
            .collect();
        for session_id in &downgraded {
            if let Some(session) = self.state.session_mut(*session_id) {
                session.workspace = SessionWorkspace::Local;
            }
        }
        if downgraded.is_empty() {
            return false;
        }
        self.save();
        true
    }

    /// Move a local task into a newly created worktree that adopts the
    /// checkout's current state — its HEAD commit plus uncommitted, including
    /// untracked, files. `name` is the picker's optional override; otherwise
    /// the daemon generates a random name. The daemon call runs on the
    /// background executor; [`Self::finish_move_to_worktree`] rebinds the
    /// task when it lands.
    pub(super) fn move_session_to_worktree(
        &mut self,
        session_id: Uuid,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_move_session_to_worktree(session_id) {
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let metadata_client = if session.has_started() {
            let Some(daemon) = self.daemon_for_session(session_id) else {
                self.show_toast(tr!("errors.daemon_disconnected"));
                cx.notify();
                return;
            };
            Some(daemon.client().clone())
        } else {
            None
        };
        let Some(project_path) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .map(|project| project.path.clone())
        else {
            return;
        };
        self.worktree_move_pending.insert(session_id);
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::WorktreeNew,
        );
        cx.notify();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let moved_from = project_path.clone();
                    let created = match workspace_client.request(
                        waku_client::WorkspaceOperation::CreateWorktreeFromCheckout {
                            project_path,
                            name,
                        },
                    )? {
                        waku_client::WorkspaceResult::WorktreeCreated { worktree } => worktree,
                        _ => anyhow::bail!("the daemon returned an invalid worktree response"),
                    };
                    // A general transcript save may be stale or list-only. Confirm
                    // the workspace separately before reporting success or sending
                    // queued prompts into it. Drafts have no daemon row yet.
                    let revision = if let Some(client) = metadata_client {
                        let reply = client.request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::UpdateTaskMetadata {
                                updates: vec![waku_protocol::task_metadata::TaskMetadataUpdate {
                                    session_id,
                                    edit:
                                        waku_protocol::task_metadata::TaskMetadataEdit::Workspace {
                                            workspace: SessionWorkspace::Worktree {
                                                path: created.path.clone(),
                                                name: created.name.clone(),
                                                branch: None,
                                                base_branch: None,
                                                adopted_by: None,
                                                borrowed: false,
                                            },
                                            moved_from: Some(moved_from),
                                        },
                                }],
                            },
                        )?;
                        let waku_client::ResponsePayload::TaskStateSaved { sessions } = reply
                        else {
                            anyhow::bail!("the daemon returned an invalid task move response");
                        };
                        Some(
                            sessions
                                .iter()
                                .find(|session| {
                                    session.id == session_id
                                        && session.workspace.path() == Some(created.path.as_path())
                                })
                                .ok_or_else(|| {
                                    anyhow::anyhow!("the daemon did not confirm the task move")
                                })?
                                .metadata_revision,
                        )
                    } else {
                        None
                    };
                    Ok((created, revision))
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_move_to_worktree(session_id, result, cx);
            });
        })
        .detach();
    }

    /// Rebind the task to the worktree the daemon created, or abandon that
    /// worktree when the move no longer applies — the task may have been
    /// removed, started a turn, or changed workspace while the request was
    /// in flight.
    fn finish_move_to_worktree(
        &mut self,
        session_id: Uuid,
        result: anyhow::Result<(waku_client::worktree::CreatedWorktree, Option<u64>)>,
        cx: &mut Context<Self>,
    ) {
        if !self.worktree_move_pending.remove(&session_id) {
            return;
        }
        let (created, revision) = match result {
            Ok(created) => created,
            Err(error) => {
                self.show_toast(tr!("errors.move_to_worktree", error = error.to_string()));
                self.drain_queued_message(session_id, cx);
                cx.notify();
                return;
            }
        };
        // The local workspace ran in the project checkout; that path is what
        // the resumed thread's context still names.
        let checkout_path = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| {
                self.state
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id)
                    .map(|project| project.path.clone())
            });
        let rebound = self.state.session_mut(session_id).is_some_and(|session| {
            // The acknowledged move may already have arrived through a catalog.
            if (!session.workspace.is_local()
                && session.workspace.path() != Some(created.path.as_path()))
                || session.is_busy()
            {
                return false;
            }
            if let Some(revision) = revision {
                session.metadata_revision = session.metadata_revision.max(revision);
            }
            session.workspace = SessionWorkspace::Worktree {
                path: created.path.clone(),
                name: created.name.clone(),
                branch: None,
                // The worktree adopted the source checkout's state; the
                // primary-checkout fallback resolves that same branch.
                base_branch: None,
                adopted_by: None,
                borrowed: false,
            };
            // A session that never started has no recorded paths to correct;
            // a started one's next prompt carries the move notice.
            if session.has_started() {
                session.workspace_moved_from = checkout_path;
            }
            true
        });
        if !rebound {
            // An acknowledged worktree belongs to the daemon's task already;
            // another client may have started work there before this callback.
            if revision.is_none() {
                self.discard_worktree_copy(created.path, cx);
            }
            self.drain_queued_message(session_id, cx);
            cx.notify();
            return;
        }
        self.finish_sidebar_member(sidebar::SidebarSelection::Session(session_id));
        // A retained runtime still runs in the old checkout; drop it so the
        // next turn starts in the worktree.
        self.reset_session_runtime(session_id);
        self.save();
        if self.state.selected_session == Some(session_id) {
            self.invalidate_workspace_queries(cx);
            self.reload_clean_right_panel_file_editors(cx);
            self.ensure_right_panel_terminals(cx);
        }
        if created.lfs_skipped {
            self.show_toast(tr!("session.worktree_lfs_skipped"));
        } else {
            self.show_toast(tr!("session.moved_to_worktree", name = created.name));
        }
        self.drain_queued_message(session_id, cx);
        cx.notify();
    }

    /// Force-remove a worktree created for a move the task can no longer
    /// take. Its content is only a copy of the source checkout's state, so
    /// nothing unique is lost.
    fn discard_worktree_copy(&self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace_client_for_path(&path) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = workspace
                    .request(waku_client::WorkspaceOperation::RemoveWorktree { path, force: true });
            })
            .detach();
    }

    /// Whether a started task can move to another project at all: it runs
    /// in the local environment — a remote path means nothing to a sandbox
    /// or cloud workspace — and at least one non-projectless project on the
    /// same daemon is not its current one. Unlike
    /// [`Self::can_move_session_to_worktree`] a busy session qualifies: the
    /// switch rebinds metadata now and the move notice reaches the provider
    /// as a hidden steer or a folded preamble on the next prompt.
    pub(super) fn can_switch_session_project(&self, session_id: Uuid) -> bool {
        if self.duo.session_id() == Some(session_id) {
            return false;
        }
        if self
            .boss_ui
            .states
            .values()
            .any(|state| state.session_id == Some(session_id))
        {
            return false;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return false;
        };
        // A friend's task belongs to their catalog, and a side chat shares
        // its parent's workspace — neither owns a project binding to move.
        if !session.has_started()
            || !session.environment().is_local()
            || session.is_side_chat()
            || self.is_friend_session(session_id)
        {
            return false;
        }
        let owner = self.daemons.session_owner(session_id);
        self.state.projects.iter().any(|project| {
            project.id != session.project_id
                && !project.is_projectless()
                && !project.temporary
                && self.daemons.project_owner(project.id) == owner
        })
    }

    /// Move a started task to `project_id`'s ordinary checkout. Targets in
    /// the same repository apply outright; a different repository confirms
    /// first — the agent lands in an unrelated codebase on a stray click
    /// otherwise. The repository check runs against the session's daemon on
    /// the background executor, so a slow or unreachable host only delays
    /// the prompt.
    pub(super) fn request_session_project_switch(
        &mut self,
        session_id: Uuid,
        project_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if session.project_id == project_id
            || !self.can_switch_session_project(session_id)
            || !self.project_switch_pending.insert(session_id)
        {
            return;
        }
        let Some(target) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            self.project_switch_pending.remove(&session_id);
            return;
        };
        if target.is_projectless()
            || self.daemons.project_owner(project_id) != self.daemons.session_owner(session_id)
        {
            self.project_switch_pending.remove(&session_id);
            return;
        }
        let to = target.path.clone();
        let Some(from) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            self.project_switch_pending.remove(&session_id);
            return;
        };
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            self.project_switch_pending.remove(&session_id);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        cx.spawn(async move |waku, cx| {
            let same_repo = cx
                .background_executor()
                .spawn(async move {
                    let from_dir = workspace
                        .request(waku_client::WorkspaceOperation::GitCommonDir { cwd: from });
                    let to_dir = workspace
                        .request(waku_client::WorkspaceOperation::GitCommonDir { cwd: to });
                    matches!(
                        (from_dir, to_dir),
                        (
                            Ok(waku_client::WorkspaceResult::GitCommonDir { dir: Some(a) }),
                            Ok(waku_client::WorkspaceResult::GitCommonDir { dir: Some(b) })
                        ) if a == b
                    )
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.project_switch_pending.remove(&session_id);
                if same_repo {
                    waku.apply_session_project_switch(session_id, project_id, false, cx);
                } else {
                    waku.confirm_session_project_switch(session_id, project_id, cx);
                }
            });
        })
        .detach();
    }

    /// The misclick guard for a cross-repository switch: confirm before the
    /// task lands in an unrelated codebase. Same-repo picks never reach
    /// this — they apply directly.
    fn confirm_session_project_switch(
        &mut self,
        session_id: Uuid,
        project_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(Project::display_name)
        else {
            return;
        };
        let answer = self.window_handle.update(cx, move |_, window, cx| {
            window.prompt(
                gpui::PromptLevel::Warning,
                &tr!("session.project_switch_confirm", name = name.clone()),
                Some(&tr!("session.project_switch_confirm_detail")),
                &[
                    gpui::PromptButton::cancel(tr!("common.cancel")),
                    gpui::PromptButton::ok(tr!("session.project_switch")),
                ],
                cx,
            )
        });
        let Ok(answer) = answer else {
            return;
        };
        cx.spawn(async move |waku, cx| {
            if answer.await.ok().map(prompt_answer_index) != Some(1) {
                return;
            }
            let _ = waku.update(cx, |waku, cx| {
                waku.apply_session_project_switch(session_id, project_id, true, cx);
            });
        })
        .detach();
    }

    /// Rebind the task to `project_id`'s ordinary checkout and queue the
    /// working-directory correction: a live steer-capable turn hears it as
    /// a hidden steer now, any other state folds it into the next outbound
    /// prompt. The transcript keeps only the marker — the notice text is
    /// provider-facing. A retained driver still runs in the old root until
    /// its turn settles, then drops so the next turn spawns in the new
    /// project; an idle runtime resets immediately.
    fn apply_session_project_switch(
        &mut self,
        session_id: Uuid,
        project_id: Uuid,
        cross_repo: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            return;
        };
        let to = project.path.clone();
        let name = project.display_name();
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let Some(from) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let busy = session.is_busy();
        let notice = AgentSession::workspace_move_notice_text(&from, &to, true, cross_repo);
        let steer = busy
            && runtime::session_has_active_provider_turn(session)
            && self
                .runtimes
                .get(&session_id)
                .is_some_and(|runtime| runtime.driver.supports_steer());
        let Some(session) = self.state.session_mut(session_id) else {
            return;
        };
        session.project_id = project_id;
        session.workspace = SessionWorkspace::Local;
        session.workspace_moved_from = None;
        session.workspace_move = Some(WorkspaceMove {
            from,
            to,
            project_switch: true,
            cross_repo,
        });
        session.push_notice_message(
            MessageRole::System,
            tr!("session.moved_to_project", name = name.clone()),
            TranscriptNotice::Status {
                kind: TranscriptNoticeStatus::ProjectSwitched,
            },
        );
        session.updated_at = unix_time();
        self.state.mark_session_dirty(session_id);
        self.save();
        if busy {
            if steer && let Some(runtime) = self.runtimes.get(&session_id) {
                runtime.driver.steer(notice, true);
            }
            self.project_switch_reset_pending.insert(session_id);
        } else {
            self.reset_session_runtime(session_id);
        }
        if self.state.selected_session == Some(session_id) {
            // The selection's project scope follows the task — activation
            // does the same when a task is picked.
            self.state.selected_project = Some(project_id);
            self.invalidate_workspace_queries(cx);
            self.reload_clean_right_panel_file_editors(cx);
            self.ensure_right_panel_terminals(cx);
        }
        self.show_toast(tr!("session.moved_to_project", name = name));
        cx.notify();
    }

    /// Recreates a session's worktree on the background executor when its
    /// directory is gone — archived tasks outlive their worktrees once
    /// archive cleanup removes them. Submission preparation runs the same
    /// restore before a turn, but surfaces like a right-panel terminal need
    /// the directory as soon as the session is back on screen, not at the
    /// first prompt. Prefers the snapshot archive cleanup left, then the
    /// session's latest checkpoint — the same order `prepare_submission`
    /// uses.
    pub(super) fn restore_missing_worktree(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if self.is_remote_session(session_id) {
            return;
        }
        let Some((project_path, path, branch)) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id && session.has_started())
            .and_then(|session| match &session.workspace {
                SessionWorkspace::Worktree { path, branch, .. } => self
                    .state
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id)
                    .map(|project| (project.path.clone(), path.clone(), branch.clone())),
                _ => None,
            })
        else {
            return;
        };
        if path.exists() {
            return;
        }
        let archive_ref = checkpoint::archive_ref(session_id);
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            return;
        };
        cx.spawn(async move |waku, cx| {
            let ensured = cx
                .background_executor()
                .spawn(async move {
                    let archived = workspace
                        .request(waku_client::WorkspaceOperation::HasRef {
                            cwd: project_path.clone(),
                            git_ref: archive_ref.clone(),
                        })
                        .is_ok_and(|result| {
                            matches!(result, waku_client::WorkspaceResult::Bool { value: true })
                        });
                    let base_ref = if archived {
                        Some(archive_ref.clone())
                    } else {
                        match workspace.request(waku_client::WorkspaceOperation::SessionTurnRefs {
                            cwd: project_path.clone(),
                            session_id,
                        }) {
                            Ok(waku_client::WorkspaceResult::TurnRefs { turn_counts }) => {
                                turn_counts.into_iter().max().map(|turn_count| {
                                    checkpoint::checkpoint_ref(session_id, turn_count)
                                })
                            }
                            _ => None,
                        }
                    };
                    let ensured =
                        match workspace.request(waku_client::WorkspaceOperation::EnsureWorktree {
                            project_path: project_path.clone(),
                            path,
                            branch,
                            base_ref,
                        }) {
                            Ok(waku_client::WorkspaceResult::WorktreeEnsured {
                                created,
                                branch,
                            }) => Some((created, branch)),
                            _ => None,
                        };
                    // The archive snapshot is single-use, same as the
                    // submission path treats it.
                    if archived && ensured.is_some() {
                        let _ = workspace.request(waku_client::WorkspaceOperation::DeleteRef {
                            cwd: project_path,
                            git_ref: archive_ref,
                        });
                    }
                    ensured
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                let Some((created, branch)) = ensured else {
                    return;
                };
                if !created {
                    return;
                }
                if let Some(session) = waku.state.session_mut(session_id)
                    && let SessionWorkspace::Worktree { branch: stored, .. } =
                        &mut session.workspace
                {
                    *stored = branch;
                }
                waku.save();
                if waku.state.selected_session == Some(session_id) {
                    waku.invalidate_workspace_queries(cx);
                    // Terminals that skipped spawning against the missing
                    // directory can bind the real cwd now.
                    waku.ensure_right_panel_terminals(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Marks an archived session's workspace for snapshot-and-remove —
    /// its worktree, or its projectless directory.
    /// [`Self::drain_pending_workspace_cleanups`] runs it once nothing can
    /// still write into the directory.
    pub(super) fn queue_archived_workspace_cleanup(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.pending_workspace_cleanups.insert(session_id);
        self.drain_pending_workspace_cleanups(cx);
    }

    /// Runs queued archived-worktree cleanups whose sessions have gone quiet.
    ///
    /// Removal waits for every writer that could still touch the worktree: a
    /// settling turn, an in-flight submission preparation, live detached
    /// work, and a queued ending-checkpoint capture — deleting the directory
    /// first would fail that capture into an error toast. Sessions that left
    /// the archived set, or were never on a worktree, drop out here. A
    /// worktree shared with an unarchived session also defers removal —
    /// the last sibling to archive removes it.
    ///
    /// A projectless task has no worktree to retire; when its project's
    /// every session is archived and quiet, the daemon zips the workspace
    /// into `~/.goddard/archives` and removes it instead.
    pub(super) fn drain_pending_workspace_cleanups(&mut self, cx: &mut Context<Self>) {
        const ARCHIVE_CLEANUP_CONCURRENCY: usize = 2;
        let available = ARCHIVE_CLEANUP_CONCURRENCY - self.workspace_cleanups_in_flight.len();
        if available == 0 {
            return;
        }
        if !self.pending_workspace_cleanups.is_empty()
            && !self.archive_cleanup_wake_scheduled
            && let Some(delay) = self.sidebar_intents.next_cleanup_wake()
        {
            self.archive_cleanup_wake_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this, cx| {
                    this.archive_cleanup_wake_scheduled = false;
                    this.drain_pending_workspace_cleanups(cx);
                });
            })
            .detach();
        }
        let mut deferred = HashSet::new();
        let mut ready = Vec::new();
        let mut projectless_ready = Vec::new();
        let mut archived_codex_runtimes = Vec::new();
        let mut pending = std::mem::take(&mut self.pending_workspace_cleanups).into_iter();
        while let Some(session_id) = pending.next() {
            if ready.len() + projectless_ready.len() == available {
                deferred.insert(session_id);
                deferred.extend(pending);
                break;
            }
            if self.workspace_cleanups_in_flight.contains(&session_id) {
                deferred.insert(session_id);
                continue;
            }
            let Some(session) = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
            else {
                continue;
            };
            if self.sidebar_intents.cleanup_deferred(session_id) {
                deferred.insert(session_id);
                continue;
            }
            // Queued by archive or by the dormant sweep; either flag
            // lapsing — an unarchive or a wake — cancels the teardown.
            if session.archived_at.is_none() && !self.session_dormant_now(session) {
                continue;
            }
            // Selecting a dormant task no longer wakes it, but its
            // worktree must not vanish while the task is on screen — the
            // dormant sweep's own candidate list skips the selection for
            // the same reason. The next drain after deselection retries.
            if Some(session_id) == self.state.selected_session {
                deferred.insert(session_id);
                continue;
            }
            let quiet = !session.is_busy()
                && session.queued_messages.is_empty()
                && !self.submission_preparations.contains(&session_id)
                && !self.session_has_live_detached_work(session_id)
                && !self.ending_checkpoint_pending(session_id);
            if !quiet {
                deferred.insert(session_id);
                continue;
            }
            // An archived chat must not keep its old Codex writer (or its
            // soon-to-be-deleted cwd) alive until the idle reaper runs.
            // Keep the cursor so unarchiving resumes the same conversation.
            if session.archived_at.is_some()
                && matches!(
                    session.provider_cursor,
                    Some(ProviderResumeCursor::Codex { .. })
                )
                && session.provider == ProviderKind::Codex
            {
                archived_codex_runtimes.push(session_id);
            }
            if session.workspace.is_borrowed() {
                continue;
            }
            if let SessionWorkspace::Worktree { path, .. } = &session.workspace {
                // Sharing may have started after the destructive choice was made.
                // Preserve the directory and warn rather than discard another task's work.
                if self.clean_archive_workspaces.contains(&session_id)
                    && self.state.sessions.iter().any(|other| {
                        other.id != session_id
                            && matches!(&other.workspace, SessionWorkspace::Worktree { path: other_path, .. } if other_path == path)
                    })
                {
                    self.show_toast(tr!("archive.clean_failed"));
                    continue;
                }
                // "New task in same worktree" clones the workspace into a
                // second session; removing the directory while a sibling is
                // still live would delete its uncommitted work. Defer until
                // every session sharing the path is archived too — the last
                // one's own cleanup performs the removal.
                let shared = self.state.sessions.iter().any(|other| {
                    other.id != session_id
                        && (other.archived_at.is_none() || other.workspace.is_borrowed())
                        && matches!(
                            &other.workspace,
                            SessionWorkspace::Worktree { path: other_path, .. }
                            if other_path == path
                        )
                });
                if shared {
                    deferred.insert(session_id);
                } else {
                    ready.push((session_id, path.clone()));
                }
            } else if let Some(path) = self.archivable_projectless_workspace(session.project_id) {
                projectless_ready.push((session_id, path));
            }
        }
        self.clean_archive_workspaces.retain(|id| {
            deferred.contains(id) || ready.iter().any(|(session_id, _)| session_id == id)
        });
        self.pending_workspace_cleanups = deferred;
        for session_id in archived_codex_runtimes {
            self.reset_session_runtime(session_id);
        }
        for (session_id, path) in projectless_ready {
            let Some(workspace) = self.workspace_client_for_session(session_id) else {
                continue;
            };
            // The existence fallback only asks the local filesystem — a
            // remote path always reads as absent here.
            let local = !self.is_remote_session(session_id);
            let archive = self
                .sidebar_intents
                .archive_cleanup_operation(self.daemons.session_owner(session_id), session_id);
            self.workspace_cleanups_in_flight.insert(session_id);
            cx.spawn(async move |waku, cx| {
                let workspace_path = path.clone();
                let removed = cx
                    .background_executor()
                    .spawn(async move {
                        if local && matches!(path.try_exists(), Ok(false)) {
                            return true;
                        }
                        workspace
                            .request(
                                waku_client::WorkspaceOperation::ArchiveProjectlessWorkspace {
                                    path: path.clone(),
                                },
                            )
                            .is_ok()
                            || (local && !path.exists())
                    })
                    .await;
                let _ = waku.update(cx, move |waku, cx| {
                    waku.finish_workspace_cleanup(
                        session_id,
                        archive,
                        &workspace_path,
                        removed,
                        cx,
                    );
                });
            })
            .detach();
        }
        for (session_id, path) in ready {
            let committed_only = self.clean_archive_workspaces.remove(&session_id);
            let Some(workspace) = self.workspace_client_for_session(session_id) else {
                if committed_only {
                    self.show_toast(tr!("archive.clean_failed"));
                }
                continue;
            };
            let local = !self.is_remote_session(session_id);
            let archive = self
                .sidebar_intents
                .archive_cleanup_operation(self.daemons.session_owner(session_id), session_id);
            self.workspace_cleanups_in_flight.insert(session_id);
            cx.spawn(async move |waku, cx| {
                let worktree_path = path.clone();
                let removed = cx
                    .background_executor()
                    .spawn(async move {
                        if local && matches!(path.try_exists(), Ok(false)) {
                            return true;
                        }
                        let git_ref = checkpoint::archive_ref(session_id);
                        let capture = if committed_only {
                            waku_client::WorkspaceOperation::CaptureCommittedRef {
                                cwd: path.clone(),
                                git_ref: git_ref.clone(),
                            }
                        } else {
                            waku_client::WorkspaceOperation::CaptureRef {
                                cwd: path.clone(),
                                git_ref: git_ref.clone(),
                            }
                        };
                        let verified = workspace
                            .request(capture)
                            .and_then(|_| {
                                workspace.request(waku_client::WorkspaceOperation::HasRef {
                                    cwd: path.clone(),
                                    git_ref,
                                })
                            })
                            .is_ok_and(|result| {
                                matches!(result, waku_client::WorkspaceResult::Bool { value: true })
                            });
                        // The force flag only runs behind a verified snapshot:
                        // a failed capture leaves the worktree on disk rather
                        // than destroying unsaved work.
                        verified
                            && (workspace
                                .request(waku_client::WorkspaceOperation::RemoveWorktree {
                                    path: path.clone(),
                                    force: true,
                                })
                                .is_ok()
                                || (local && !path.exists()))
                    })
                    .await;
                let _ = waku.update(cx, move |waku, cx| {
                    if !removed && committed_only {
                        waku.show_toast(tr!("archive.clean_failed"));
                    }
                    waku.finish_workspace_cleanup(session_id, archive, &worktree_path, removed, cx);
                });
            })
            .detach();
        }
    }

    fn finish_workspace_cleanup(
        &mut self,
        session_id: Uuid,
        archive: Option<Uuid>,
        path: &Path,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        self.workspace_cleanups_in_flight.remove(&session_id);
        let current_archive = self
            .sidebar_intents
            .archive_cleanup_operation(self.daemons.session_owner(session_id), session_id);
        if archive == current_archive {
            // Refreshes during this attempt are duplicates. A later refresh
            // can retry a failure or pick up a distinct archive operation.
            self.pending_workspace_cleanups.remove(&session_id);
            if removed && let Some(operation) = archive {
                self.sidebar_intents.mark_workspace_cleaned(operation);
            }
        }
        if removed {
            self.close_workspace_terminals(session_id, path, cx);
        }
        self.drain_pending_workspace_cleanups(cx);
    }

    /// Snapshot-and-remove the clean worktrees of dormant sessions, on the
    /// same background cadence as the sidebar's other scans.
    ///
    /// Auto-dormancy has no dialog to warn through, so only a spotless
    /// checkout — nothing uncommitted, nothing unpushed — is torn down
    /// unattended. A dirty worktree stays on disk until the task wakes, the
    /// user sweeps it by hand, or it turns clean on a later pass. Sessions
    /// the sweep itself queued through the archive drain are left to it.
    pub(super) fn ensure_dormant_worktree_sweeps(&self, cx: &mut Context<Self>) {
        const DORMANT_SWEEP_RESCAN: Duration = Duration::from_secs(600);
        // Leave daemon worker capacity for interactive workspace requests.
        const DORMANT_SWEEP_CONCURRENCY: usize = 2;
        if self.dormant_sweep_in_flight.get()
            || self
                .dormant_sweep_scanned_at
                .get()
                .is_some_and(|instant| instant.elapsed() < DORMANT_SWEEP_RESCAN)
        {
            return;
        }
        self.dormant_sweep_scanned_at.set(Some(Instant::now()));
        let generation = self.dormant_sweep_generation.get().wrapping_add(1);
        self.dormant_sweep_generation.set(generation);
        // Entries mean "swept or in flight", not history: waking a session
        // resets its eligibility for the next pass.
        self.dormant_worktrees_swept
            .borrow_mut()
            .retain(|session_id| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == *session_id)
                    .is_some_and(|session| self.session_dormant_now(session))
            });
        let candidates: Vec<_> = self
            .state
            .sessions
            .iter()
            .filter(|session| self.dormant_worktree_sweep_candidate(session))
            .map(|session| session.id)
            .collect();
        if candidates.is_empty() {
            return;
        }
        self.dormant_sweep_in_flight.set(true);
        cx.spawn(async move |waku, cx| {
            let mut candidates = candidates.into_iter();
            let mut running = FuturesUnordered::new();
            loop {
                while running.len() < DORMANT_SWEEP_CONCURRENCY {
                    let Some(session_id) = candidates.next() else {
                        break;
                    };
                    // A candidate may wait minutes behind other worktrees.
                    // Resolve its current workspace and eligibility only
                    // when a worker slot becomes free.
                    let next = waku.update(cx, |waku, _| {
                        if waku.dormant_sweep_generation.get() != generation {
                            return None;
                        }
                        let session = waku
                            .state
                            .sessions
                            .iter()
                            .find(|session| session.id == session_id)
                            .filter(|session| waku.dormant_worktree_sweep_candidate(session))?;
                        let SessionWorkspace::Worktree {
                            path, base_branch, ..
                        } = &session.workspace
                        else {
                            return None;
                        };
                        let path = path.clone();
                        let base = base_branch.clone();
                        let workspace = waku.workspace_client_for_session(session_id)?;
                        let local = !waku.is_remote_session(session_id);
                        waku.dormant_worktrees_swept.borrow_mut().insert(session_id);
                        Some((workspace, path, base, local))
                    });
                    let Ok(Some((workspace, path, base, local))) = next else {
                        continue;
                    };
                    let worktree_path = path.clone();
                    let executor = cx.background_executor().clone();
                    running.push(async move {
                        let removed = executor
                            .spawn(async move {
                                // Nothing to tear down — a remote path can't be
                                // probed here, but the daemon's own preview request
                                // fails on a missing cwd either way.
                                if local && !path.exists() {
                                    return true;
                                }
                                let clean = matches!(
                                    workspace.request(
                                        waku_client::WorkspaceOperation::InspectArchivePreview {
                                            cwd: path.clone(),
                                            base,
                                            eligibility_only: true,
                                        },
                                    ),
                                    Ok(waku_client::WorkspaceResult::ArchivePreview {
                                        preview: Some(preview)
                                    }) if preview.files.is_empty() && preview.unpushed_commits.is_empty()
                                );
                                if !clean {
                                    return false;
                                }
                                let git_ref = checkpoint::archive_ref(session_id);
                                let verified = workspace
                                    .request(waku_client::WorkspaceOperation::CaptureRef {
                                        cwd: path.clone(),
                                        git_ref: git_ref.clone(),
                                    })
                                    .and_then(|_| {
                                        workspace.request(waku_client::WorkspaceOperation::HasRef {
                                            cwd: path.clone(),
                                            git_ref,
                                        })
                                    })
                                    .is_ok_and(|result| {
                                        matches!(result, waku_client::WorkspaceResult::Bool { value: true })
                                    });
                                // Same contract as the archive drain: the force flag
                                // only runs behind a verified snapshot.
                                verified
                                    && (workspace
                                        .request(waku_client::WorkspaceOperation::RemoveWorktree {
                                            path: path.clone(),
                                            force: true,
                                        })
                                        .is_ok()
                                        || (local && !path.exists()))
                            })
                            .await;
                        (session_id, worktree_path, removed)
                    });
                }
                let Some((session_id, worktree_path, removed)) = running.next().await else {
                    break;
                };
                let _ = waku.update(cx, move |waku, cx| {
                    if waku.dormant_sweep_generation.get() != generation {
                        return;
                    }
                    if removed {
                        waku.close_workspace_terminals(session_id, &worktree_path, cx);
                    } else {
                        // Dirty, gone, or failed — recheck on a later pass.
                        waku.dormant_worktrees_swept
                            .borrow_mut()
                            .remove(&session_id);
                    }
                });
            }
            let _ = waku.update(cx, |waku, _| {
                if waku.dormant_sweep_generation.get() == generation {
                    waku.dormant_sweep_in_flight.set(false);
                    waku.dormant_sweep_scanned_at.set(Some(Instant::now()));
                }
            });
        })
        .detach();
    }

    fn dormant_worktree_sweep_candidate(&self, session: &AgentSession) -> bool {
        !session.workspace.is_borrowed()
            && session.has_started()
            && session.archived_at.is_none()
            && !session.is_busy()
            && Some(session.id) != self.state.selected_session
            && self.session_dormant_now(session)
            && !self.pending_workspace_cleanups.contains(&session.id)
            && !self.dormant_worktrees_swept.borrow().contains(&session.id)
            && matches!(session.workspace, SessionWorkspace::Worktree { .. })
            && !self.state.sessions.iter().any(|other| {
                other.workspace.is_borrowed() && other.workspace.path() == session.workspace.path()
            })
    }

    /// The workspace a projectless project's archived sessions can retire:
    /// every session on the project is archived and past the same writers
    /// the worktree cleanup waits for, and the path is a real workspace —
    /// never `~/.goddard` itself, which the oldest layout used as a cwd and now
    /// holds configuration.
    fn archivable_projectless_workspace(&self, project_id: Uuid) -> Option<PathBuf> {
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)?;
        if !project.has_projectless_workspace()
            || crate::projectless::is_legacy_root_path(&project.path)
        {
            return None;
        }
        let all_retired = self
            .state
            .sessions
            .iter()
            .filter(|session| session.project_id == project_id)
            .all(|session| {
                session.archived_at.is_some()
                    && !session.is_busy()
                    && !self.submission_preparations.contains(&session.id)
                    && !self.session_has_live_detached_work(session.id)
                    && !self.ending_checkpoint_pending(session.id)
            });
        all_retired.then(|| project.path.clone())
    }

    /// Bring back a projectless workspace archive cleanup zipped away. The
    /// daemon extracts the recorded archive into the project path — or
    /// recreates an empty directory when none was captured — so an
    /// unarchived chat always lands in a real cwd.
    pub(super) fn restore_archived_projectless_workspace(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id && session.has_started())
            .and_then(|session| {
                self.state
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id)
            })
            .filter(|project| {
                project.has_projectless_workspace()
                    && !crate::projectless::is_legacy_root_path(&project.path)
            })
            .map(|project| project.path.clone())
        else {
            return;
        };
        let Some(workspace) = self.workspace_client_for_session(session_id) else {
            return;
        };
        cx.spawn(async move |waku, cx| {
            let restored = cx
                .background_executor()
                .spawn(async move {
                    workspace
                        .request(
                            waku_client::WorkspaceOperation::RestoreProjectlessWorkspace { path },
                        )
                        .is_ok_and(|result| {
                            matches!(result, waku_client::WorkspaceResult::Bool { value: true })
                        })
                })
                .await;
            if restored {
                let _ = waku.update(cx, move |waku, cx| {
                    if waku.state.selected_session == Some(session_id) {
                        waku.invalidate_workspace_queries(cx);
                        // Terminals that skipped spawning against the missing
                        // directory can bind the real cwd now.
                        waku.ensure_right_panel_terminals(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Retire terminals in a removed workspace. Pinned groups keep their PTYs
    /// as standalone terminals; unpinned groups close with the workspace.
    fn close_workspace_terminals(
        &mut self,
        session_id: Uuid,
        workspace_path: &Path,
        cx: &mut Context<Self>,
    ) {
        for action in workspace_terminal_cleanup(&self.terminal_records, session_id, workspace_path)
        {
            match action {
                WorkspaceTerminalCleanup::Detach(id) => self.detach_terminal_to_group(id, cx),
                WorkspaceTerminalCleanup::Close(id) => self.close_terminal(id, cx),
            }
        }
    }

    /// Move across the active view's keyboard rows and reveal list entries.
    pub(super) fn move_worktree_picker_highlight(
        &mut self,
        direction: &str,
        actions: &[WorktreePickerAction],
        cx: &mut Context<Self>,
    ) {
        if actions.is_empty() {
            self.worktree_picker_highlight = None;
            cx.notify();
            return;
        }
        let step: i64 = if direction == "up" { -1 } else { 1 };
        let next = match self.worktree_picker_highlight {
            Some(index) => (index as i64 + step).rem_euclid(actions.len() as i64) as usize,
            None if step < 0 => actions.len() - 1,
            None => 0,
        };
        self.worktree_picker_highlight = Some(next);
        if self.worktree_picker_existing && next > 0 {
            self.worktree_picker_list.scroll_to_reveal_item(next - 1);
        }
        cx.notify();
    }

    /// `true` asks the caller to dismiss the picker after this entity update
    /// ends. Closing sooner runs the toggle observer, which re-enters `Waku`
    /// and double-leases the entity.
    pub(super) fn confirm_worktree_picker_action(
        &mut self,
        actions: &[WorktreePickerAction],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let action = self
            .worktree_picker_highlight
            .and_then(|index| actions.get(index))
            .or_else(|| actions.first())
            .cloned();
        match action {
            Some(WorktreePickerAction::BrowseExisting) => {
                self.open_existing_worktrees(window, cx);
                false
            }
            Some(WorktreePickerAction::Existing { path, name, branch }) => {
                if let Some(session_id) = self.ensure_workspace_subject_session(cx) {
                    let same_path = self
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.workspace.path() == Some(path.as_path()));
                    if same_path {
                        return true;
                    }
                    self.select_workspace_for(
                        session_id,
                        SessionWorkspace::Worktree {
                            path,
                            name,
                            branch,
                            base_branch: None,
                            adopted_by: None,
                            borrowed: true,
                        },
                        cx,
                    );
                }
                true
            }
            Some(WorktreePickerAction::Current { .. }) => true,
            Some(WorktreePickerAction::Local) => {
                if let Some(session_id) = self.ensure_workspace_subject_session(cx) {
                    self.select_workspace_for(session_id, SessionWorkspace::Local, cx);
                }
                true
            }
            Some(WorktreePickerAction::Move) => {
                let name = self
                    .worktree_name_input
                    .read(cx)
                    .content()
                    .trim()
                    .to_owned();
                if let Some(session_id) = self.workspace_subject().0 {
                    self.move_session_to_worktree(
                        session_id,
                        (!name.is_empty()).then_some(name),
                        cx,
                    );
                }
                true
            }
            Some(WorktreePickerAction::Create { base_ref }) => {
                let name = self
                    .worktree_name_input
                    .read(cx)
                    .content()
                    .trim()
                    .to_owned();
                if let Some(session_id) = self.ensure_workspace_subject_session(cx) {
                    self.create_workspace_worktree_for(
                        session_id,
                        (!name.is_empty()).then_some(name),
                        base_ref,
                        cx,
                    );
                }
                true
            }
            None => false,
        }
    }
}

pub(super) fn existing_worktree_name(path: &Path) -> String {
    // Goddard checkouts repeat the repository leaf: worktrees/repo/name/repo.
    let parent = path.parent();
    let namespaced = path.ancestors().nth(3).and_then(Path::file_name)
        == Some(std::ffi::OsStr::new("worktrees"))
        && parent.and_then(Path::parent).and_then(Path::file_name) == path.file_name();
    let name = if namespaced {
        parent.and_then(Path::file_name)
    } else {
        path.file_name()
    };
    name.map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl Waku {
    fn open_existing_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (_, project_id) = self.workspace_subject();
        let Some(project_id) = project_id else {
            return;
        };
        let Some(cwd) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.path.clone())
        else {
            return;
        };
        self.worktree_picker_existing = true;
        self.worktree_picker_entries = None;
        self.worktree_search.update(cx, |input, cx| input.clear(cx));
        self.worktree_picker_generation = self.worktree_picker_generation.wrapping_add(1);
        let generation = self.worktree_picker_generation;
        self.refilter_existing_worktrees(cx);
        let focus = self.worktree_search.read(cx).focus_handle(cx);
        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        let Some(workspace) = self.workspace_client_for_project(project_id) else {
            self.worktree_picker_entries = Some(Err(tr!("errors.daemon_disconnected")));
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::ListWorktrees {
                        cwd,
                        skip_status: true,
                    })? {
                        waku_client::WorkspaceResult::RepoWorktrees {
                            entries: Some(entries),
                        } => Ok(entries),
                        _ => anyhow::bail!("Could not load worktrees"),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.worktree_picker_generation != generation
                    || this.workspace_subject().1 != Some(project_id)
                {
                    return;
                }
                this.worktree_picker_entries = Some(result.map_err(|error| error.to_string()));
                this.refilter_existing_worktrees(cx);
            });
        })
        .detach();
    }

    pub(super) fn refilter_existing_worktrees(&mut self, cx: &mut Context<Self>) {
        let query = self
            .worktree_search
            .read(cx)
            .content()
            .trim()
            .to_lowercase();
        let (_, project_id) = self.workspace_subject();
        let project_path = self
            .state
            .projects
            .iter()
            .find(|project| Some(project.id) == project_id)
            .map(|project| &project.path);
        let mut actions = vec![WorktreePickerAction::Local];
        if let Some(Ok(entries)) = &self.worktree_picker_entries {
            for entry in entries {
                if entry.is_main || Some(&entry.path) == project_path {
                    continue;
                }
                let name = existing_worktree_name(&entry.path);
                if !query.is_empty()
                    && !name.to_lowercase().contains(&query)
                    && !entry.path.to_string_lossy().to_lowercase().contains(&query)
                    && !entry
                        .branch
                        .as_ref()
                        .is_some_and(|branch| branch.to_lowercase().contains(&query))
                {
                    continue;
                }
                actions.push(WorktreePickerAction::Existing {
                    path: entry.path.clone(),
                    name,
                    branch: entry.branch.clone(),
                });
            }
        }
        self.worktree_picker_list.reset(actions.len() - 1);
        self.worktree_picker_highlight = if query.is_empty() || actions.len() == 1 {
            None
        } else {
            Some(1)
        };
        self.worktree_picker_actions = Rc::new(actions);
        cx.notify();
    }

    pub(super) fn existing_worktree_picker(
        &self,
        cx: &Context<Self>,
    ) -> Option<ExistingWorktreePicker> {
        self.worktree_picker_existing
            .then(|| ExistingWorktreePicker {
                weak: cx.entity().downgrade(),
                search: self.worktree_search.clone(),
                actions: self.worktree_picker_actions.clone(),
                list: self.worktree_picker_list.clone(),
                highlight: self.worktree_picker_highlight,
                workspace: self.workspace_subject_workspace().unwrap_or_default(),
                back_focus: self.worktree_picker_back_focus.clone(),
                message: match &self.worktree_picker_entries {
                    None => Some(tr!("workspace.loading_worktrees")),
                    Some(Err(_)) => Some(tr!("workspace.load_worktrees_failed")),
                    Some(Ok(_)) if self.worktree_picker_actions.len() == 1 => Some(
                        if self.worktree_search.read(cx).content().trim().is_empty() {
                            tr!("workspace.no_existing_worktrees")
                        } else {
                            tr!("workspace.no_matching_worktrees")
                        },
                    ),
                    _ => None,
                },
            })
    }
}

pub(super) struct ExistingWorktreePicker {
    weak: WeakEntity<Waku>,
    search: Entity<TextInput>,
    actions: Rc<Vec<WorktreePickerAction>>,
    list: ListState,
    highlight: Option<usize>,
    workspace: SessionWorkspace,
    back_focus: FocusHandle,
    message: Option<String>,
}

impl ExistingWorktreePicker {
    pub(super) fn render(&self, popover: &ContextMenuHandle, cx: &mut App) -> AnyElement {
        let theme = Theme::current(cx);
        let back_weak = self.weak.clone();
        let back = move |window: &mut Window, cx: &mut App| {
            let _ = back_weak.update(cx, |this, cx| {
                this.worktree_picker_existing = false;
                this.worktree_picker_highlight = None;
                let focus = this.worktree_name_input.read(cx).focus_handle(cx);
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
                cx.notify();
            });
        };
        let back = Rc::new(back);
        let back_click = back.clone();
        let back_confirm = back.clone();
        let back_key = back;
        let next_weak = self.weak.clone();
        let next_actions = self.actions.clone();
        let previous_weak = self.weak.clone();
        let previous_actions = self.actions.clone();
        let confirm_weak = self.weak.clone();
        let confirm_actions = self.actions.clone();
        let confirm_popover = popover.clone();
        let local_weak = self.weak.clone();
        let local_popover = popover.clone();
        let rows = self.actions.clone();
        let row_weak = self.weak.clone();
        let row_popover = popover.clone();
        let selected_path = self.workspace.path().map(Path::to_path_buf);
        let highlight = self.highlight;
        div()
            .w(px(320.0))
            .rounded(px(16.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.raised)
            .shadow_lg()
            .flex()
            .flex_col()
            .tab_group()
            .on_action(move |_: &SelectNextEntry, _, cx| {
                let _ = next_weak.update(cx, |this, cx| {
                    this.move_worktree_picker_highlight("down", &next_actions, cx)
                });
            })
            .on_action(move |_: &SelectPreviousEntry, _, cx| {
                let _ = previous_weak.update(cx, |this, cx| {
                    this.move_worktree_picker_highlight("up", &previous_actions, cx)
                });
            })
            .on_action(move |_: &ConfirmEntry, window, cx| {
                let close = confirm_weak
                    .update(cx, |this, cx| {
                        this.confirm_worktree_picker_action(&confirm_actions, window, cx)
                    })
                    .unwrap_or(false);
                if close {
                    confirm_popover.close(window, cx);
                    window.refresh();
                }
            })
            .child(
                div()
                    .h(px(52.0))
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        icon_button("worktree-picker-back", "icons/arrow-left.svg", theme)
                            .size(px(28.0))
                            .track_focus(&self.back_focus)
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.overlay_strong))
                            .tooltip(Tooltip::text(tr!("workspace.back_to_options")))
                            .on_click(move |_, window, cx| back_click(window, cx))
                            .on_action(move |_: &ConfirmEntry, window, cx| {
                                cx.stop_propagation();
                                back_confirm(window, cx);
                            })
                            .on_key_down(move |event, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    cx.stop_propagation();
                                    back_key(window, cx);
                                }
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.0))
                            .px(px(10.0))
                            .rounded(px(11.0))
                            .bg(theme.surface)
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(icon("icons/search.svg", 15.0, theme.text_secondary))
                            .child(div().flex_1().min_w_0().child(self.search.clone())),
                    ),
            )
            .child(
                div().px(px(4.0)).child(
                    div()
                        .id("existing-worktrees-local")
                        .h(px(PICKER_ROW_HEIGHT))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_default()
                        .when(highlight == Some(0), |row| row.bg(theme.overlay_strong))
                        .hover(|row| row.bg(theme.overlay))
                        .child(icon("icons/local.svg", 12.0, theme.text))
                        .child(
                            div()
                                .flex_1()
                                .ui_text(TextRole::Action)
                                .child(tr!("workspace.local")),
                        )
                        .when(self.workspace.is_local(), |row| {
                            row.child(icon("icons/check.svg", 11.0, theme.text_secondary))
                        })
                        .on_click(move |_, window, cx| {
                            let close = local_weak
                                .update(cx, |this, cx| {
                                    this.worktree_picker_highlight = Some(0);
                                    this.confirm_worktree_picker_action(
                                        &[WorktreePickerAction::Local],
                                        window,
                                        cx,
                                    )
                                })
                                .unwrap_or(false);
                            if close {
                                local_popover.close(window, cx);
                                window.refresh();
                            }
                        }),
                ),
            )
            .child(
                div()
                    .mx(px(12.0))
                    .my(px(4.0))
                    .h(hairline())
                    .bg(theme.separator),
            )
            .when_some(self.message.clone(), |element, message| {
                element.child(
                    div()
                        .px(px(14.0))
                        .py(px(16.0))
                        .ui_text(TextRole::Detail)
                        .text_color(theme.text_tertiary)
                        .child(message),
                )
            })
            .when(self.actions.len() > 1, |element| {
                element.child(
                    div()
                        .h(px(((self.actions.len() - 1) as f32 * 48.0).min(240.0)))
                        .px(px(4.0))
                        .child(
                            list(self.list.clone(), move |index, _, _| {
                                let Some(WorktreePickerAction::Existing { path, name, .. }) =
                                    rows.get(index + 1)
                                else {
                                    return div().into_any_element();
                                };
                                let action = rows[index + 1].clone();
                                let weak = row_weak.clone();
                                let popover = row_popover.clone();
                                div()
                                    .id(SharedString::from(format!("existing-worktree-{index}")))
                                    .h(px(48.0))
                                    .px(px(8.0))
                                    .rounded(px(8.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .cursor_default()
                                    .when(highlight == Some(index + 1), |row| {
                                        row.bg(theme.overlay_strong)
                                    })
                                    .hover(|row| row.bg(theme.overlay))
                                    .child(icon("icons/fork.svg", 12.0, theme.text))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .ui_text(TextRole::RowTitle)
                                                    .text_color(theme.text)
                                                    .child(name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .ui_text(TextRole::Detail)
                                                    .text_color(theme.text_tertiary)
                                                    .child(path.display().to_string()),
                                            ),
                                    )
                                    .when(selected_path.as_ref() == Some(path), |row| {
                                        row.child(icon(
                                            "icons/check.svg",
                                            11.0,
                                            theme.text_secondary,
                                        ))
                                    })
                                    .on_click(move |_, window, cx| {
                                        let close = weak
                                            .update(cx, |this, cx| {
                                                this.worktree_picker_highlight = Some(0);
                                                this.confirm_worktree_picker_action(
                                                    &[action.clone()],
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .unwrap_or(false);
                                        if close {
                                            popover.close(window, cx);
                                            window.refresh();
                                        }
                                    })
                                    .into_any_element()
                            })
                            .size_full(),
                        ),
                )
            })
            .child(div().h(px(4.0)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_cleanup_preserves_pinned_groups_and_closes_unpinned_groups() {
        let session = Uuid::from_u128(1);
        let pinned = Uuid::from_u128(2);
        let pane = Uuid::from_u128(3);
        let unpinned = Uuid::from_u128(4);
        let standalone = Uuid::from_u128(5);
        let unrelated = Uuid::from_u128(6);
        let workspace = Path::new("/workspace/task");
        let record = |session, pinned, directory: &Path, pane_of, panes| TerminalRecord {
            session,
            pinned,
            working_directory: Some(directory.to_path_buf()),
            last_working_directory: None,
            workspace_directory: None,
            opened_at: 42,
            custom_title: None,
            pane_of,
            panes,
            pane_layout: None,
        };
        let mut records = HashMap::from([
            (
                pinned,
                record(Some(session), true, workspace, None, vec![pane]),
            ),
            (
                pane,
                record(Some(session), false, workspace, Some(pinned), vec![]),
            ),
            (
                unpinned,
                record(Some(session), false, workspace, None, vec![]),
            ),
            (
                standalone,
                record(None, false, &workspace.join("nested"), None, vec![]),
            ),
            (
                unrelated,
                record(None, false, Path::new("/elsewhere"), None, vec![]),
            ),
        ]);
        let actions = workspace_terminal_cleanup(&records, session, workspace);
        assert_eq!(actions.len(), 3);
        assert!(actions.contains(&WorkspaceTerminalCleanup::Detach(pinned)));
        assert!(actions.contains(&WorkspaceTerminalCleanup::Close(unpinned)));
        assert!(actions.contains(&WorkspaceTerminalCleanup::Close(standalone)));

        // A later cleanup still sees the detached group's old cwd. Neither
        // the anchor nor its unpinned pane may be closed through that match.
        records.get_mut(&pinned).unwrap().session = None;
        records.get_mut(&pane).unwrap().session = None;
        let actions = workspace_terminal_cleanup(&records, session, workspace);
        assert_eq!(actions.len(), 2);
        assert!(actions.contains(&WorkspaceTerminalCleanup::Close(unpinned)));
        assert!(actions.contains(&WorkspaceTerminalCleanup::Close(standalone)));
    }

    #[gpui::test]
    fn existing_worktree_results_have_a_visible_row(cx: &mut gpui::TestAppContext) {
        struct PickerView(ExistingWorktreePicker, ContextMenuHandle);

        impl gpui::Render for PickerView {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.render(&self.1, cx))
            }
        }

        let list = ListState::new(1, ListAlignment::Top, px(100.0));
        let (_, cx) = cx.add_window_view(|window, cx| {
            PickerView(
                ExistingWorktreePicker {
                    weak: WeakEntity::new_invalid(),
                    search: cx.new(|cx| TextInput::new(window, cx)),
                    actions: Rc::new(vec![
                        WorktreePickerAction::Local,
                        WorktreePickerAction::Existing {
                            name: "feature".into(),
                            path: "/repo/feature".into(),
                            branch: None,
                        },
                    ]),
                    list: list.clone(),
                    highlight: None,
                    workspace: SessionWorkspace::Local,
                    back_focus: cx.focus_handle(),
                    message: None,
                },
                ContextMenuHandle::new(cx),
            )
        });
        cx.run_until_parked();
        let viewport = list.viewport_bounds();
        assert!(viewport.size.height > px(0.0), "{viewport:?}");
        let row = list.bounds_for_item(0).expect("loaded worktree row");
        assert!(viewport.size.height >= row.size.height);
        assert!(row.size.height > px(0.0) && row.size.width > px(0.0));
    }

    #[test]
    fn existing_worktrees_show_their_name_in_both_checkout_layouts() {
        assert_eq!(
            existing_worktree_name(Path::new("/dev/worktrees/goddard/keen-flute/goddard")),
            "keen-flute"
        );
        assert_eq!(
            existing_worktree_name(Path::new("/dev/worktrees/feature")),
            "feature"
        );
        assert_eq!(existing_worktree_name(Path::new("/dev/project")), "project");
    }

    #[test]
    fn create_rows_skip_the_default_when_the_checkout_sits_on_it() {
        let actions =
            worktree_picker_create_actions(&SessionWorkspace::Local, "main", Some("main"));

        assert_eq!(
            actions,
            vec![WorktreePickerAction::Create {
                base_ref: Some("main".to_owned())
            }]
        );
    }

    #[test]
    fn create_rows_offer_the_default_alongside_a_different_checkout() {
        let actions =
            worktree_picker_create_actions(&SessionWorkspace::Local, "feature", Some("main"));

        assert_eq!(
            actions,
            vec![
                WorktreePickerAction::Create {
                    base_ref: Some("feature".to_owned())
                },
                WorktreePickerAction::Create {
                    base_ref: Some("main".to_owned())
                }
            ]
        );
    }

    #[test]
    fn remembered_base_joins_only_when_it_names_a_new_ref() {
        let distinct = SessionWorkspace::NewWorktree {
            base_branch: Some("develop".to_owned()),
        };
        let actions = worktree_picker_create_actions(&distinct, "feature", Some("main"));
        assert_eq!(actions.len(), 3);
        assert_eq!(
            actions[2],
            WorktreePickerAction::Create {
                base_ref: Some("develop".to_owned())
            }
        );

        // Matching the default branch or the checked-out ref adds no row.
        let on_default = SessionWorkspace::NewWorktree {
            base_branch: Some("main".to_owned()),
        };
        assert_eq!(
            worktree_picker_create_actions(&on_default, "feature", Some("main")).len(),
            2
        );
        let on_current = SessionWorkspace::NewWorktree {
            base_branch: Some("feature".to_owned()),
        };
        assert_eq!(
            worktree_picker_create_actions(&on_current, "feature", Some("main")).len(),
            2
        );
    }

    #[test]
    fn unknown_default_still_offers_the_daemon_resolved_row() {
        let actions = worktree_picker_create_actions(&SessionWorkspace::Local, "main", None);

        assert_eq!(
            actions,
            vec![
                WorktreePickerAction::Create {
                    base_ref: Some("main".to_owned())
                },
                WorktreePickerAction::Create { base_ref: None }
            ]
        );
    }

    #[test]
    fn a_worktree_picks_a_base_until_its_draft_starts() {
        let worktree = SessionWorkspace::Worktree {
            path: PathBuf::from("/tmp/draft-worktree"),
            name: "draft".to_owned(),
            branch: None,
            base_branch: Some("main".to_owned()),
            adopted_by: None,
            borrowed: false,
        };
        let draft = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        assert!(workspace_picks_base(&worktree, Some(&draft)));
        let mut borrowed_draft = draft.clone();
        borrowed_draft.workspace = worktree.clone();
        if let SessionWorkspace::Worktree { borrowed, .. } = &mut borrowed_draft.workspace {
            *borrowed = true;
        }
        assert!(!workspace_picks_base(
            &borrowed_draft.workspace,
            Some(&borrowed_draft)
        ));

        // Once the session has started the picker is an ordinary checkout
        // selector again.
        let mut started = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        started.detail_loaded = false;
        assert!(!workspace_picks_base(&worktree, Some(&started)));

        assert!(workspace_picks_base(
            &SessionWorkspace::NewWorktree { base_branch: None },
            Some(&started)
        ));
        assert!(!workspace_picks_base(
            &SessionWorkspace::Local,
            Some(&draft)
        ));
        assert!(!workspace_picks_base(&worktree, None));
    }
}
