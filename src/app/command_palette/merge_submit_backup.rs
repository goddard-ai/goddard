use super::*;
use waku_protocol::landing::{
    MergeSubmitBackupOutcome, MergeSubmitBackupProject, MergeSubmitBackupRemote,
    MergeSubmitBackupTarget,
};
use waku_protocol::{Command, ResponsePayload};

#[derive(Default)]
pub(super) struct BackupPicker {
    project: Option<Uuid>,
    info: Option<MergeSubmitBackupProject>,
    remote: Option<MergeSubmitBackupRemote>,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
    request: Uuid,
}

impl CommandPaletteView {
    pub(super) fn backup_placeholder(self) -> String {
        match self {
            Self::BackupProjects => tr!("command_palette.backup_projects"),
            Self::BackupRemotes => tr!("command_palette.backup_remotes"),
            Self::BackupBranch => tr!("command_palette.backup_branch"),
            _ => unreachable!("only backup views have backup placeholders"),
        }
    }
}

impl Waku {
    pub(super) fn open_backup_projects(&mut self, cx: &mut Context<Self>) {
        self.command_palette.backup = BackupPicker::default();
        self.set_backup_view(CommandPaletteView::BackupProjects, cx);
    }

    pub(super) fn set_backup_view(&mut self, view: CommandPaletteView, cx: &mut Context<Self>) {
        self.command_palette.view = view;
        self.command_palette.backup.error = None;
        self.command_palette.search.update(cx, |input, cx| {
            input.set_placeholder(view.backup_placeholder(), cx);
            input.clear(cx);
        });
        self.refresh_command_palette_results("", false, cx);
        cx.notify();
    }

    pub(super) fn inspect_backup(&mut self, project: Uuid, cx: &mut Context<Self>) {
        self.command_palette.backup = BackupPicker {
            project: Some(project),
            ..BackupPicker::default()
        };
        self.set_backup_view(CommandPaletteView::BackupRemotes, cx);
        self.backup_request(
            project,
            Command::InspectMergeSubmitBackup {
                project_id: project,
            },
            cx,
        );
    }

    pub(super) fn pick_backup_remote(
        &mut self,
        remote: MergeSubmitBackupRemote,
        cx: &mut Context<Self>,
    ) {
        self.command_palette.backup.remote = Some(remote);
        self.set_backup_view(CommandPaletteView::BackupBranch, cx);
    }

    pub(super) fn confirm_backup(
        &mut self,
        target: MergeSubmitBackupTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.command_palette.backup.project else {
            return;
        };
        let Some(project_name) = self
            .state
            .projects
            .iter()
            .find(|row| row.id == project)
            .map(|row| row.display_name())
        else {
            return;
        };
        let destination = format!("{}/{}", target.remote.name, target.branch);
        let message = tr!(
            "command_palette.backup_confirm",
            target = destination.clone()
        );
        let detail = tr!(
            "command_palette.backup_confirm_detail",
            project = project_name,
            source = target.qa_branch.clone(),
            target = destination,
            repository = target.remote.destination.clone()
        );
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &message,
            Some(&detail),
            &[
                gpui::PromptButton::cancel(tr!("common.cancel")),
                gpui::PromptButton::ok(tr!("command_palette.backup_enable")),
            ],
            cx,
        );
        cx.spawn(async move |waku, cx| {
            if answer.await.ok().map(prompt_answer_index) != Some(1) {
                return;
            }
            let _ = waku.update(cx, |waku, cx| {
                waku.backup_request(
                    project,
                    Command::ConfigureMergeSubmitBackup {
                        project_id: project,
                        target: Some(target),
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn backup_request(
        &mut self,
        project: Uuid,
        command: Command,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = self.daemon_for_project(project) else {
            self.command_palette.backup.error = Some(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let client = daemon.client();
        let disabling = matches!(
            &command,
            Command::ConfigureMergeSubmitBackup { target: None, .. }
        );
        let request = Uuid::new_v4();
        self.command_palette.backup.request = request;
        self.command_palette.backup.pending = true;
        self.command_palette.backup.error = None;
        cx.notify();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.request(Uuid::nil(), Uuid::nil(), command) })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.command_palette.open || waku.command_palette.backup.request != request {
                    return;
                }
                waku.command_palette.backup.pending = false;
                match result {
                    Ok(ResponsePayload::MergeSubmitBackupProject { project: info }) => {
                        waku.command_palette.backup.info = Some(info);
                    }
                    Ok(ResponsePayload::Ack) => {
                        waku.show_success_toast(if disabling {
                            tr!("command_palette.backup_disabled")
                        } else {
                            tr!("command_palette.backup_enabled")
                        });
                        waku.inspect_backup(project, cx);
                        return;
                    }
                    Ok(ResponsePayload::MergeSubmitBackupRetried { backup, sha }) => {
                        match backup {
                            MergeSubmitBackupOutcome::Pushed { .. } => waku.show_success_toast(
                                tr!("command_palette.backup_complete", sha = short_sha(&sha)),
                            ),
                            MergeSubmitBackupOutcome::Failed { error, .. } => {
                                waku.show_toast(error)
                            }
                        }
                        waku.inspect_backup(project, cx);
                        return;
                    }
                    Ok(_) => {
                        waku.command_palette.backup.error =
                            Some(tr!("command_palette.backup_unavailable"));
                    }
                    Err(error) => {
                        waku.command_palette.backup.error = Some(error.to_string());
                    }
                }
                let query = waku.command_palette.search.read(cx).content().to_owned();
                waku.refresh_command_palette_results(&query, true, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_backup_results(&mut self, query: &str, preserve_selection: bool) {
        let view = self.command_palette.view;
        let picker = &self.command_palette.backup;
        let candidates = match view {
            CommandPaletteView::BackupProjects => self.backup_project_candidates(),
            CommandPaletteView::BackupRemotes => {
                let project = picker.project.zip(picker.info.as_ref());
                project.map_or_else(Vec::new, |(id, info)| backup_remote_candidates(id, info))
            }
            CommandPaletteView::BackupBranch => picker
                .info
                .as_ref()
                .zip(picker.remote.as_ref())
                .map_or_else(Vec::new, |(project, remote)| {
                    let branch = if query.trim().is_empty() {
                        project
                            .state
                            .as_ref()
                            .filter(|state| state.target.remote.name == remote.name)
                            .map_or_else(
                                || format!("backup/{}", project.qa_branch),
                                |state| state.target.branch.clone(),
                            )
                    } else {
                        query.trim().to_owned()
                    };
                    let target = MergeSubmitBackupTarget {
                        qa_branch: project.qa_branch.clone(),
                        remote: remote.clone(),
                        branch,
                    };
                    vec![backup_item(
                        PaletteSection::Branches,
                        tr!(
                            "command_palette.backup_review",
                            target = format!("{}/{}", remote.name, target.branch)
                        ),
                        remote.destination.clone(),
                        PaletteAction::ConfirmBackup(target),
                        0,
                    )]
                }),
            _ => unreachable!("only backup views have backup results"),
        };
        let selected = preserve_selection
            .then(|| {
                self.command_palette
                    .results
                    .get(self.command_palette.selected)
            })
            .flatten()
            .map(|item| item.action.clone());
        self.command_palette.results =
            if query.trim().is_empty() || view == CommandPaletteView::BackupBranch {
                candidates
            } else {
                self.score_run_script_items(candidates, query)
            };
        self.finish_drill_in_refresh(
            selected,
            (view == CommandPaletteView::BackupProjects)
                .then_some(PaletteAction::ChooseBackupProject),
        );
    }

    fn backup_project_candidates(&self) -> Vec<CommandPaletteItem> {
        let projects = self
            .state
            .projects
            .iter()
            .filter(|project| !project.is_projectless() && !project.temporary)
            .collect::<Vec<_>>();
        let current = self.selected_session().map(|session| session.project_id);
        let recent = self.task_switcher.recent_project_ids(&self.state.sessions);
        run_script::run_script_project_order(current, &recent, &projects)
            .into_iter()
            .enumerate()
            .filter_map(|(order, id)| {
                let project = projects.iter().find(|project| project.id == id)?;
                let mut detail =
                    settings::abbreviate_home_path(&project.path, self.home_directory.as_deref());
                if let waku_client::DaemonKey::Remote(host) = self.project_host(id)
                    && let Some(host) = self.remote_host_name(host)
                {
                    detail = format!("{detail} · {host}");
                }
                Some(backup_item(
                    PaletteSection::Projects,
                    project.display_name(),
                    detail,
                    PaletteAction::ChooseBackupProject(id),
                    order,
                ))
            })
            .collect()
    }
}

fn backup_remote_candidates(id: Uuid, info: &MergeSubmitBackupProject) -> Vec<CommandPaletteItem> {
    let mut items = Vec::new();
    if let Some(state) = &info.state {
        let target = &state.target;
        let name = format!("{}/{}", target.remote.name, target.branch);
        let current_remote = info
            .remotes
            .iter()
            .find(|remote| remote.name == target.remote.name);
        let confirmed = info.qa_branch == target.qa_branch
            && current_remote.is_some_and(|remote| remote.fingerprint == target.remote.fingerprint);
        let last = state
            .last_backed_up
            .as_deref()
            .map(short_sha)
            .unwrap_or_else(|| tr!("command_palette.backup_no_commit"));
        if let Some(remote) = current_remote {
            let status = if confirmed {
                tr!("command_palette.backup_last", sha = last.clone())
            } else {
                tr!("command_palette.backup_reconfirm")
            };
            items.push(backup_item(
                PaletteSection::Branches,
                tr!("command_palette.backup_edit", target = name.clone()),
                format!("{} → {name} · {status}", info.qa_branch),
                PaletteAction::ChooseBackupRemote(remote.clone()),
                items.len(),
            ));
        }
        if let Some(attempt) = &state.pending
            && confirmed
        {
            let status = attempt
                .error
                .clone()
                .unwrap_or_else(|| tr!("command_palette.backup_unfinished"));
            items.push(backup_item(
                PaletteSection::Branches,
                tr!(
                    "command_palette.backup_retry",
                    sha = short_sha(&attempt.sha)
                ),
                format!(
                    "{status} · {}",
                    tr!("command_palette.backup_last", sha = last)
                ),
                PaletteAction::RetryBackup(id),
                items.len(),
            ));
        }
        items.push(backup_item(
            PaletteSection::Branches,
            tr!("command_palette.backup_disable"),
            format!("{} → {name}", target.qa_branch),
            PaletteAction::DisableBackup(id),
            items.len(),
        ));
    }
    for remote in &info.remotes {
        if info
            .state
            .as_ref()
            .is_some_and(|state| state.target.remote.name == remote.name)
        {
            continue;
        }
        items.push(backup_item(
            PaletteSection::Branches,
            remote.name.clone(),
            remote.destination.clone(),
            PaletteAction::ChooseBackupRemote(remote.clone()),
            items.len(),
        ));
    }
    items
}

fn backup_item(
    section: PaletteSection,
    label: String,
    detail: String,
    action: PaletteAction,
    order: usize,
) -> CommandPaletteItem {
    let search_text = format!("{label} {detail}");
    CommandPaletteItem {
        section,
        label,
        detail: Some(detail),
        icon: PaletteIcon::Asset("icons/git-branch.svg"),
        shortcut: None,
        action,
        content_match: None,
        search_text,
        order,
        recency: 0,
    }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(8).collect()
}
