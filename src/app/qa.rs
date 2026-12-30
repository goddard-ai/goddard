//! Isolated QA snapshot, checklist, terminal, and Boss Chat composer.
mod batch;
// The mount stays empty until the Guided QA controller can verify attempts and promotion.
#[allow(dead_code)]
mod guided_shell;
// The Guided QA window wires this adapter in a separate integration.
#[allow(dead_code)]
pub(super) mod prepared;
#[allow(dead_code)]
mod reviewer_flow;
mod scenarios;
use super::*;
use crate::ui::style::{DesktopStyle, TextRole};
use gpui::{TitlebarOptions, WindowOptions};
use waku_client::persistence::QaSessionRecord;
use waku_client::workspace::{QaConfig, WorkspaceOperation, WorkspaceResult};

pub(super) struct QaSetup {
    project_id: Uuid,
    start_after_save: bool,
    dev: Entity<TextInput>,
    install: Entity<TextInput>,
    branch: Entity<TextInput>,
    ready: Entity<TextInput>,
    targets: Entity<TextInput>,
    local_only: bool,
    server_url: Entity<TextInput>,
    pending: bool,
    error: Option<String>,
}

pub(super) struct QaWindow {
    pub record: QaSessionRecord,
    batch: batch::State,
    guided: Option<Entity<guided_shell::GuidedShell>>,
    parent: WeakEntity<Waku>,
    terminal: Option<Uuid>,
    finishing: bool,
    completed: bool,
    clean: bool,
    error: Option<String>,
    check_error: Option<String>,
    status: Option<String>,
}

impl Waku {
    pub(super) fn guided_qa_mounted(&self) -> bool {
        self.qa_window
            .as_ref()
            .is_some_and(|qa| qa.guided.is_some())
    }

    pub(super) fn qa_entry_label(&self, project_id: Uuid) -> Option<String> {
        let saved = self
            .state
            .qa_sessions
            .values()
            .find(|record| record.project_id == project_id);
        let setup_needed = self
            .state
            .qa_configs
            .get(&project_id)
            .is_none_or(|config| config.ready_branch.trim().is_empty());
        reviewer_flow::entry_label(
            saved.is_some(),
            saved.is_some_and(|record| {
                record.config.ready_branch.trim().is_empty()
                    || record.checkout.original_head.is_some()
            }),
            saved.and_then(|record| self.qa_progress.get(&record.session_id).copied()),
            saved.is_some_and(|record| self.qa_results_available.contains(&record.session_id)),
            setup_needed,
            self.qa_counts.get(&project_id).copied(),
        )
    }

    pub(super) fn open_qa_entry(
        &mut self,
        project_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self
            .state
            .qa_sessions
            .values()
            .find(|record| record.project_id == project_id);
        if let Some(session) = saved.map(|record| record.session_id)
            && self.qa_results_available.contains(&session)
            && let Some(handle) = self.qa_windows.get(&session)
            && handle
                .update(cx, |this, window, cx| {
                    this.show_guided_qa_results(window, cx);
                    window.activate_window();
                })
                .is_ok()
        {
            return;
        }
        self.begin_qa(project_id, false, window, cx);
    }

    pub(super) fn qa_accepts_submission(&self, session_id: Uuid) -> bool {
        self.qa_window
            .as_ref()
            .is_none_or(|qa| qa.record.session_id == session_id && !qa.finishing && !qa.completed)
    }

    pub(super) fn begin_qa(
        &mut self,
        project_id: Uuid,
        edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.qa_sessions_enabled {
            return;
        }
        if self.qa_pending_projects.contains(&project_id) {
            self.show_toast(tr!("qa.preparing"));
            return;
        }
        if !edit {
            if let Some(record) = self
                .state
                .qa_sessions
                .values()
                .find(|r| r.project_id == project_id)
                .cloned()
            {
                self.resume_qa_window(record, cx);
                return;
            }
            if let Some(config) = self
                .state
                .qa_configs
                .get(&project_id)
                .filter(|c| !c.ready_branch.trim().is_empty())
                .cloned()
            {
                self.prepare_qa(project_id, config, cx);
                return;
            }
        }
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id) else {
            return;
        };
        let cwd = project.path.clone();
        let preferred_branch = project
            .qa_branch
            .clone()
            .unwrap_or_else(|| self.state.qa_branch.clone());
        let saved = self
            .qa_window
            .as_ref()
            .map(|q| q.record.config.clone())
            .or_else(|| self.state.qa_configs.get(&project_id).cloned());
        let field = |label: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextInput::new(window, cx)
                    .tab_index(0)
                    .accessibility_label(label)
            })
        };
        let dev = field(tr!("qa.dev_command"), window, cx);
        let install = field(tr!("qa.install_command"), window, cx);
        let branch = field(tr!("qa.branch"), window, cx);
        let server_url = field("Existing server URL (optional)".into(), window, cx);
        window.focus(&dev.read(cx).focus_handle(cx), cx);
        self.qa_setup = Some(QaSetup {
            project_id,
            start_after_save: !edit,
            dev,
            install,
            branch,
            ready: field("Ready branch".into(), window, cx),
            targets: field("Open targets".into(), window, cx),
            local_only: false,
            server_url,
            pending: true,
            error: None,
        });
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(config) = saved {
                        return Ok(config);
                    }
                    match waku_client::WorkspaceClient::new(client).request(
                        WorkspaceOperation::QaDefaults {
                            cwd,
                            preferred_branch,
                        },
                    )? {
                        WorkspaceResult::QaDefaults { config } => Ok(config),
                        _ => anyhow::bail!("unexpected QA setup response"),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(setup) = this
                    .qa_setup
                    .as_mut()
                    .filter(|s| s.project_id == project_id)
                else {
                    return;
                };
                setup.pending = false;
                match result {
                    Ok(mut config) => {
                        if config.ready_branch.trim().is_empty() {
                            config.ready_branch = "next".into();
                        }
                        setup.local_only = config.local_only;
                        setup
                            .ready
                            .update(cx, |i, cx| i.set_content(config.ready_branch, cx));
                        setup
                            .targets
                            .update(cx, |i, cx| i.set_content(config.open_targets, cx));
                        setup
                            .server_url
                            .update(cx, |input, cx| input.set_content(config.server_url, cx));
                        setup
                            .dev
                            .update(cx, |input, cx| input.set_content(config.dev_command, cx));
                        setup.install.update(cx, |input, cx| {
                            input.set_content(config.install_command, cx)
                        });
                        setup
                            .branch
                            .update(cx, |input, cx| input.set_content(config.branch, cx));
                    }
                    Err(error) => setup.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_qa_setup(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.qa_setup.as_ref().filter(|s| !s.pending) else {
            return;
        };
        let project = setup.project_id;
        let start = setup.start_after_save;
        let config = QaConfig {
            ready_branch: setup.ready.read(cx).content().trim().to_owned(),
            open_targets: setup.targets.read(cx).content().trim().to_owned(),
            local_only: setup.local_only,
            server_url: setup.server_url.read(cx).content().trim().to_owned(),
            dev_command: setup.dev.read(cx).content().trim().to_owned(),
            install_command: setup.install.read(cx).content().trim().to_owned(),
            branch: setup.branch.read(cx).content().trim().to_owned(),
        };
        if config.ready_branch.is_empty() || config.branch.is_empty() {
            if let Some(setup) = &mut self.qa_setup {
                setup.error = Some(tr!("qa.required"));
            }
            cx.notify();
            return;
        }
        if !config.server_url.is_empty()
            && !(config.server_url.starts_with("http://")
                || config.server_url.starts_with("https://"))
        {
            if let Some(setup) = &mut self.qa_setup {
                setup.error = Some("Use an http:// or https:// server URL.".into());
            }
            cx.notify();
            return;
        }
        if let Some(q) = &self.qa_window
            && (q.record.config.ready_branch != config.ready_branch
                || q.record.config.branch != config.branch
                || q.record.config.local_only != config.local_only)
        {
            self.qa_setup.as_mut().unwrap().error =
                Some("End this session before changing branches or synchronization.".into());
            cx.notify();
            return;
        }
        if self.qa_window.is_some() {
            self.save_qa_config(project, config, start, cx);
            return;
        }
        let Some(path) = self
            .state
            .projects
            .iter()
            .find(|p| p.id == project)
            .map(|p| p.path.clone())
        else {
            return;
        };
        let b = waku_vcs::qa_checks::Branches {
            pending: config.branch.clone(),
            ready: config.ready_branch.clone(),
            sync: !config.local_only,
        };
        self.qa_setup.as_mut().unwrap().pending = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { b.configure(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(setup) = this.qa_setup.as_mut().filter(|s| s.project_id == project) else {
                    return;
                };
                setup.pending = false;
                if let Err(e) = result {
                    setup.error = Some(format!("{e:#}"));
                    cx.notify();
                    return;
                }
                this.save_qa_config(project, config, start, cx);
            });
        })
        .detach();
    }
    fn save_qa_config(
        &mut self,
        project: Uuid,
        config: QaConfig,
        start: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(shell) = self
            .qa_window
            .as_ref()
            .filter(|qa| qa.record.project_id == project)
            .and_then(|qa| qa.guided.as_ref())
        {
            shell.update(cx, |shell, cx| shell.save_settings(config, cx));
            self.qa_setup = None;
            cx.notify();
            return;
        }
        if let Some(q) = self
            .qa_window
            .as_mut()
            .filter(|q| q.record.project_id == project)
        {
            q.record.config = config.clone();
            let record = q.record.clone();
            let _ = q.parent.update(cx, |parent, _| {
                parent
                    .state
                    .qa_configs
                    .insert(project, record.config.clone());
                parent.state.qa_sessions.insert(record.session_id, record);
                parent.save();
            });
            self.qa_setup = None;
            self.initialize_batch(cx);
            cx.notify();
            return;
        }
        self.state.qa_configs.insert(project, config.clone());
        self.save();
        if start {
            self.prepare_qa(project, config, cx);
        } else {
            self.qa_setup = None;
            cx.notify();
        }
    }

    fn prepare_qa(&mut self, project_id: Uuid, config: QaConfig, cx: &mut Context<Self>) {
        let Some(project) = self.state.projects.iter().find(|p| p.id == project_id) else {
            return;
        };
        let cwd = project.path.clone();
        if !self.qa_pending_projects.insert(project_id) {
            return;
        }
        if let Some(setup) = &mut self.qa_setup {
            setup.pending = true;
            setup.error = None;
        }
        let daemon = self.daemon.clone();
        let branch = config.branch.clone();
        let ready = config.ready_branch.clone();
        let sync = !config.local_only;
        self.show_toast(tr!("qa.preparing"));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let connection = daemon.independent_connection()?;
                    let actual = waku_vcs::qa_checks::configured(&cwd)?;
                    anyhow::ensure!(
                        actual.as_ref().is_some_and(|b| b.ready == ready
                            && b.pending == branch
                            && b.sync == sync),
                        "QA configuration changed. Reopen project QA settings before testing."
                    );
                    let checkout = match waku_client::WorkspaceClient::new(daemon.client())
                        .request(WorkspaceOperation::QaStart { cwd, branch })?
                    {
                        WorkspaceResult::QaStarted { checkout } => checkout,
                        _ => anyhow::bail!("unexpected QA checkout response"),
                    };
                    Ok::<_, anyhow::Error>((checkout, connection))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.qa_pending_projects.remove(&project_id);
                match result {
                    Ok((checkout, connection)) => {
                        let record = QaSessionRecord {
                            session_id: checkout.session_id.unwrap_or_else(Uuid::new_v4),
                            project_id,
                            checkout,
                            config,
                        };
                        this.state
                            .qa_sessions
                            .insert(record.session_id, record.clone());
                        this.state.qa_session_ids.insert(record.session_id);
                        this.save();
                        this.qa_setup = None;
                        this.open_qa_window(record, connection, cx);
                    }
                    Err(error) => {
                        if let Some(setup) = &mut this.qa_setup {
                            setup.pending = false;
                            setup.error = Some(format!("{error:#}"));
                        }
                        this.show_toast(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn resume_qa_window(&mut self, record: QaSessionRecord, cx: &mut Context<Self>) {
        if let Some(handle) = self.qa_windows.get(&record.session_id)
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let project_id = record.project_id;
        if !self.qa_pending_projects.insert(project_id) {
            return;
        }
        let daemon = self.daemon.clone();
        // Older sessions can only be closed. Keep the record if Git cannot safely restore the checkout.
        let recovery = (record.config.ready_branch.trim().is_empty()
            || record.checkout.original_head.is_some())
        .then(|| record.checkout.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let connection = daemon.independent_connection()?;
                    if let Some(checkout) = recovery {
                        waku_client::WorkspaceClient::new(connection.client()).request(
                            WorkspaceOperation::QaFinish {
                                cwd: checkout.worktree.path.clone(),
                                checkout,
                            },
                        )?;
                        return anyhow::Ok(None);
                    }
                    Ok(Some(connection))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.qa_pending_projects.remove(&project_id);
                match result {
                    Ok(Some(connection)) => this.open_qa_window(record, connection, cx),
                    Ok(None) => {
                        this.forget_qa_checkout(record.session_id);
                        this.show_toast(
                            "Previous QA session closed. Start QA again to confirm your branches.",
                        );
                        cx.notify();
                    }
                    Err(error) => this.show_toast(format!("{error:#}")),
                }
            });
        })
        .detach();
    }

    fn open_qa_window(
        &mut self,
        record: QaSessionRecord,
        daemon: waku_client::DaemonSupervisor,
        cx: &mut Context<Self>,
    ) {
        let id = record.session_id;
        let project_id = record.project_id;
        self.qa_pending_projects.insert(project_id);
        let qa = QaWindow {
            batch: Default::default(),
            guided: None,
            record,
            parent: cx.entity().downgrade(),
            terminal: None,
            finishing: false,
            completed: false,
            clean: false,
            error: None,
            check_error: None,
            status: None,
        };
        let bounds = Bounds::centered(None, size(px(630.0), px(800.0)), cx);
        let result = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(tr!("qa.window_title").into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(480.0), px(560.0))),
                ..Default::default()
            },
            move |window, cx| Waku::new_window(window, cx, daemon, Some(qa)),
        );
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                this.qa_pending_projects.remove(&project_id);
                cx.notify();
                match result {
                    Ok(handle) => {
                        this.qa_windows.insert(id, handle);
                    }
                    Err(error) => this.show_toast(format!("{error:#}")),
                }
            });
        })
        .detach();
    }

    pub(super) fn initialize_qa_window(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.qa_window.as_ref().map(|qa| qa.record.clone()) else {
            return;
        };
        let is_new = !self
            .state
            .sessions
            .iter()
            .any(|s| s.id == record.session_id);
        if is_new {
            let mut session = self
                .state
                .new_session(record.project_id, self.state.last_provider);
            session.auto_route = false;
            session.id = record.session_id;
            session.title = format!("QA: {}", record.checkout.qa_branch);
            session.environment = SessionEnvironment::Local;
            session.workspace = SessionWorkspace::Worktree {
                path: record.checkout.worktree.path.clone(),
                name: record.checkout.worktree.name.clone(),
                branch: None,
                base_branch: Some(record.checkout.base_branch.clone()),
                adopted_by: None,
                borrowed: false,
            };
            self.daemons
                .claim_session(session.id, waku_client::DaemonKey::Local);
            self.state.push_session(session);
        }
        self.sidebar_visible = false;
        self.settings_page = None;
        self.selected_terminal = None;
        self.git_panel_visible = false;
        self.select_session(record.session_id, cx);
        self.right_panel_surfaces.clear();
        self.right_panel_active_surface = None;
        if !self.guided_qa_mounted() {
            self.initialize_batch(cx);
        }
        self.poll_qa_checkout(cx);
    }

    fn start_qa_server(&mut self, cx: &mut Context<Self>) {
        if self
            .qa_window
            .as_ref()
            .is_none_or(|qa| qa.completed || qa.finishing)
        {
            return;
        }
        self.stop_qa_server(cx);
        let Some(qa) = &self.qa_window else {
            return;
        };
        if !qa.record.config.server_url.is_empty() || qa.record.config.dev_command.is_empty() {
            return;
        }
        let mut command = waku_client::qa::server_command(&qa.record.config);
        if let Some(server) = &qa.batch.server {
            #[cfg(unix)]
            {
                command.script = format!(
                    "export GODDARD_QA_WS_URL='{}'\n{}",
                    server.url, command.script
                );
            }
            #[cfg(windows)]
            {
                command.script = format!(
                    "$env:GODDARD_QA_WS_URL='{}'\n{}",
                    server.url, command.script
                );
            }
        }
        let surface = RightPanelSurface::new_terminal();
        let Some(id) = surface.terminal_id() else {
            return;
        };
        command.name = Some(tr!("qa.server"));
        self.right_panel_terminal_commands.insert(id, command);
        if let Some(qa) = &mut self.qa_window {
            qa.terminal = Some(id);
        }
        self.open_right_panel_surface(surface, cx);
    }

    pub(super) fn qa_window_can_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(q) = self.qa_window.as_ref() else {
            return true;
        };
        if q.finishing {
            self.show_toast("Wait for QA to finish updating before closing.");
            cx.notify();
            return false;
        }
        let id = q.record.session_id;
        let _ = q.parent.update(cx, |parent, cx| {
            parent.qa_progress.remove(&id);
            parent.qa_results_available.remove(&id);
            cx.notify();
        });
        true
    }

    pub(super) fn stop_qa_server(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.qa_window.as_mut().and_then(|qa| qa.terminal.take()) {
            self.drop_terminal(id, cx);
        }
    }

    fn poll_qa_checkout(&mut self, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(checkout)) = this.update(cx, |this, _| {
                    this.qa_window
                        .as_ref()
                        .filter(|qa| !qa.completed)
                        .map(|qa| qa.record.checkout.clone())
                }) else {
                    break;
                };
                let client = daemon.client();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let distance = waku_vcs::qa::pending_distance(&checkout)?;
                        waku_client::WorkspaceClient::new(client)
                            .request(WorkspaceOperation::QaCheck {
                                cwd: checkout.worktree.path.clone(),
                                checkout,
                            })
                            .map(|_| distance)
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if let Some(qa) = &mut this.qa_window {
                            if let Ok(n) = &result
                                && qa.batch.distance != *n
                            {
                                qa.batch.distance = *n;
                                cx.notify();
                            }
                            let clean = result.is_ok();
                            let error = result.err().map(|e| format!("{e:#}"));
                            if !qa.finishing
                                && !qa.completed
                                && (clean != qa.clean || error != qa.check_error)
                            {
                                qa.clean = clean;
                                qa.check_error = error;
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        })
        .detach();
    }

    fn forget_qa_checkout(&mut self, id: Uuid) {
        self.state.qa_sessions.remove(&id);
        self.qa_progress.remove(&id);
        self.qa_results_available.remove(&id);
        self.save();
    }

    fn promote_qa(&mut self, cx: &mut Context<Self>) {
        if self.batch_server_failed(cx) {
            return;
        }
        let Some(qa) = self
            .qa_window
            .as_mut()
            .filter(|q| q.guided.is_none() && q.clean && !q.finishing && !q.completed)
        else {
            return;
        };
        if !qa.batch.passed() {
            return;
        }
        qa.finishing = true;
        qa.error = None;
        let record = qa.record.clone();
        let parent = qa.parent.clone();
        let client = self.daemon.client();
        self.stop_qa_server(cx);
        cx.spawn(async move |this, cx| {
            let checkout = record.checkout.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    waku_client::WorkspaceClient::new(client.clone()).request(
                        WorkspaceOperation::QaPromote {
                            cwd: checkout.worktree.path.clone(),
                            checkout: checkout.clone(),
                        },
                    )?;
                    // Git refuses dirty removal. Preserve the checkout on any cleanup failure.
                    let workspace = waku_client::WorkspaceClient::new(client);
                    let cleanup = workspace.request(WorkspaceOperation::QaFinish {
                        cwd: checkout.worktree.path.clone(),
                        checkout: checkout.clone(),
                    });
                    match cleanup {
                        Ok(_) => anyhow::Ok(None),
                        Err(error) => Ok(Some(format!(
                            "Checkout kept at {}: {error:#}",
                            checkout.worktree.path.display()
                        ))),
                    }
                })
                .await;
            let completed = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                if completed {
                    this.stop_qa_server(cx);
                }
                if let Some(qa) = &mut this.qa_window {
                    qa.finishing = false;
                    match result {
                        Ok(cleanup_error) => {
                            qa.completed = true;
                            qa.batch.server = None;
                            qa.check_error = None;
                            qa.status =
                                Some(tr!("qa.promoted", branch = qa.record.checkout.base_branch));
                            qa.error = cleanup_error;
                        }
                        Err(error) => qa.error = Some(format!("{error:#}")),
                    }
                }
                if !completed {
                    this.start_qa_server(cx);
                }
                cx.notify();
            });
            if completed {
                let _ = parent.update(cx, |parent, _| {
                    parent.forget_qa_checkout(record.session_id);
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn discard_qa(&mut self, cx: &mut Context<Self>) {
        let Some(qa) = self
            .qa_window
            .as_mut()
            .filter(|q| !q.finishing && !q.completed)
        else {
            return;
        };
        qa.finishing = true;
        qa.error = None;
        let record = qa.record.clone();
        let parent = qa.parent.clone();
        self.stop_qa_server(cx);
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let retained = cx
                .background_executor()
                .spawn(async move {
                    let workspace = waku_client::WorkspaceClient::new(client);
                    let checkout = record.checkout;
                    // Isolated reviews may finish while retaining corrections.
                    workspace
                        .request(WorkspaceOperation::QaFinish {
                            cwd: checkout.worktree.path.clone(),
                            checkout: checkout.clone(),
                        })
                        .err()
                        .map(|e| {
                            format!(
                                "Checkout kept at {}: {e:#}",
                                checkout.worktree.path.display()
                            )
                        })
                })
                .await;
            let _ = parent.update(cx, |parent, _| {
                parent.forget_qa_checkout(record.session_id);
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(qa) = &mut this.qa_window {
                    qa.finishing = false;
                    qa.completed = true;
                    qa.batch.server = None;
                    qa.check_error = None;
                    qa.error = retained;
                    qa.status = Some(tr!("qa.discarded"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn qa_server_status(&self, cx: &App) -> String {
        if self
            .qa_window
            .as_ref()
            .is_some_and(|qa| !qa.record.config.server_url.is_empty())
        {
            return "Using existing server".into();
        }
        let terminal = self
            .qa_window
            .as_ref()
            .and_then(|qa| qa.terminal)
            .and_then(|id| self.right_panel_terminals.get(&id));
        match terminal {
            Some(view) if view.read(cx).command_running() => tr!("qa.command_running"),
            Some(view) => match view.read(cx).last_command_exit() {
                Some(code) => tr!("qa.command_exited", code = code),
                None => tr!("qa.command_stopped"),
            },
            None => tr!("qa.command_stopped"),
        }
    }

    fn dismiss_qa_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.qa_setup = None;
        if let Some(shell) = self.qa_window.as_ref().and_then(|qa| qa.guided.as_ref()) {
            shell.update(cx, |shell, cx| shell.focus_content(window, cx));
        } else {
            window.focus(&self.composer_focus(cx), cx);
        }
        cx.notify();
    }

    pub(super) fn render_qa_setup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let setup = self.qa_setup.as_ref()?;
        let theme = Theme::current(cx);
        let name = self
            .state
            .projects
            .iter()
            .find(|p| p.id == setup.project_id)
            .map(|p| p.display_name())
            .unwrap_or_default();
        let field = |id: &'static str, label: String, input: Entity<TextInput>| {
            div()
                .w_full()
                .px(px(20.0))
                .py(px(16.0))
                .rounded(px(16.0))
                .bg(theme.raised)
                .flex()
                .items_center()
                .gap(px(20.0))
                .child(div().w(px(180.0)).text_size(sp(13.0)).child(label))
                .child(TextField::new(id, input).flex_1())
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.35))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("qa-setup")
                        .max_h_full()
                        .overflow_y_scroll()
                        .tab_group()
                        .w(px(680.0))
                        .max_w_full()
                        .p(px(28.0))
                        .rounded(px(20.0))
                        .bg(theme.surface)
                        .text_color(theme.text)
                        .flex()
                        .flex_col()
                        .gap(px(20.0))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape"
                                && this.qa_setup.as_ref().is_some_and(|s| !s.pending)
                            {
                                this.dismiss_qa_setup(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(div().text_size(sp(20.0)).child(tr!("qa.setup")))
                        .child(
                            div()
                                .text_size(sp(13.0))
                                .text_color(theme.text_secondary)
                                .child(name),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(field("qa-dev", tr!("qa.dev_command"), setup.dev.clone()))
                                .child(field(
                                    "qa-install",
                                    tr!("qa.install_optional"),
                                    setup.install.clone(),
                                ))
                                .child(field("qa-branch", tr!("qa.branch"), setup.branch.clone()))
                                .child(field("qa-ready", "Ready branch (next)".into(),setup.ready.clone()))
                                .child(field("qa-targets","Open (label=URL or command, separated by |)".into(),setup.targets.clone()))
                                .child(settings::settings_button("qa-sync",if setup.local_only{"Origin sync off"}else{"Origin sync on"}.into(),true,false,true,theme,cx,|this,_,cx|{if let Some(q)=&mut this.qa_setup{q.local_only=!q.local_only;cx.notify();}}))
                                .child(field(
                                    "qa-server-url",
                                    "Existing server URL (optional)".into(),
                                    setup.server_url.clone(),
                                ))
                                .child(div().text_size(sp(12.0)).text_color(theme.text_secondary).child("QA runs in an isolated checkout. If you reuse an external server, restart it on the tested revision after refreshing.")),
                        )
                        .children(setup.error.as_ref().map(|error| {
                            div()
                                .text_size(sp(12.0))
                                .text_color(theme.danger)
                                .child(error.clone())
                        }))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.0))
                                .child(settings::settings_button(
                                    "qa-cancel",
                                    tr!("common.cancel"),
                                    !setup.pending,
                                    false,
                                    false,
                                    theme,
                                    cx,
                                    |this, window, cx| this.dismiss_qa_setup(window, cx),
                                ))
                                .child(settings::settings_button(
                                    "qa-start",
                                    if setup.pending {
                                        tr!("qa.preparing")
                                    } else if !setup.start_after_save {
                                        tr!("common.save")
                                    } else {
                                        tr!("qa.start")
                                    },
                                    !setup.pending,
                                    false,
                                    false,
                                    theme,
                                    cx,
                                    |this, _, cx| this.confirm_qa_setup(cx),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_qa_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_browser_webviews(window, cx);
        self.schedule_time_label_wake(cx);
        self.render_batch(window, cx)
    }
}
