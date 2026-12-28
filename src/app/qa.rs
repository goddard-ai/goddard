//! A QA session composes the normal chat, commit review, and terminal surfaces.
mod batch;
mod scenarios;
use super::*;
use crate::ui::style::{DesktopStyle, TextRole};
use gpui::{TitlebarOptions, WindowOptions};
use waku_client::persistence::QaSessionRecord;
use waku_client::workspace::{QaConfig, WorkspaceOperation, WorkspaceResult};

pub(super) struct QaSetup {
    pub(super) provider: ProviderKind,
    pub(super) model: Option<String>,
    project_id: Uuid,
    start_after_save: bool,
    dev: Entity<TextInput>,
    install: Entity<TextInput>,
    branch: Entity<TextInput>,
    ready: Entity<TextInput>,
    targets: Entity<TextInput>,
    local_only: bool,
    primary_checkout: bool,
    dependencies_ready: bool,
    server_url: Entity<TextInput>,
    pending: bool,
    error: Option<String>,
}

pub(super) struct QaWindow {
    pub record: QaSessionRecord,
    batch: batch::State,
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
            if let Some(config) = self.state.qa_configs.get(&project_id).cloned() {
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
            provider: self.state.last_provider,
            model: self.state.last_model.clone(),
            start_after_save: !edit,
            dev,
            install,
            branch,
            ready: field("Ready branch".into(), window, cx),
            targets: field("Open targets".into(), window, cx),
            local_only: false,
            primary_checkout: false,
            dependencies_ready: false,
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
                    Ok(config) => {
                        setup.primary_checkout = config.primary_checkout;
                        setup.local_only = config.local_only;
                        setup
                            .ready
                            .update(cx, |i, cx| i.set_content(config.ready_branch, cx));
                        setup
                            .targets
                            .update(cx, |i, cx| i.set_content(config.open_targets, cx));
                        setup.dependencies_ready = config.dependencies_ready;
                        setup
                            .server_url
                            .update(cx, |input, cx| input.set_content(config.server_url, cx));
                        if let Some(provider) = config.provider {
                            setup.provider = provider;
                            setup.model = config.model;
                        }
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
            primary_checkout: setup.primary_checkout
                && setup.ready.read(cx).content().trim().is_empty(),
            dependencies_ready: setup.dependencies_ready,
            server_url: setup.server_url.read(cx).content().trim().to_owned(),
            provider: Some(setup.provider),
            model: setup.model.clone(),
            dev_command: setup.dev.read(cx).content().trim().to_owned(),
            install_command: setup.install.read(cx).content().trim().to_owned(),
            branch: setup.branch.read(cx).content().trim().to_owned(),
        };
        if (config.ready_branch.is_empty()
            && config.dev_command.is_empty()
            && config.server_url.is_empty())
            || config.branch.is_empty()
        {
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
        if !config.ready_branch.is_empty() {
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
                    let Some(setup) = this.qa_setup.as_mut().filter(|s| s.project_id == project)
                    else {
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
            return;
        }
        self.save_qa_config(project, config, start, cx);
    }
    fn save_qa_config(
        &mut self,
        project: Uuid,
        config: QaConfig,
        start: bool,
        cx: &mut Context<Self>,
    ) {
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

    fn prepare_qa(&mut self, project_id: Uuid, mut config: QaConfig, cx: &mut Context<Self>) {
        if config.provider.is_none() {
            config.provider = Some(self.state.last_provider);
            config.model.clone_from(&self.state.last_model);
        }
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
        let primary_checkout = config.primary_checkout;
        let ready = config.ready_branch.clone();
        self.show_toast(tr!("qa.preparing"));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let connection = daemon.independent_connection()?;
                    let actual = waku_vcs::qa_checks::configured(&cwd)?;
                    anyhow::ensure!(
                        actual.as_ref().map_or("", |b| b.ready.as_str()) == ready,
                        "QA configuration changed. Reopen project QA settings before testing."
                    );
                    let checkout = match waku_client::WorkspaceClient::new(daemon.client())
                        .request(WorkspaceOperation::QaStart {
                            cwd,
                            branch,
                            primary_checkout,
                        })? {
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
                        let record = this
                            .state
                            .qa_sessions
                            .get(&record.session_id)
                            .cloned()
                            .unwrap_or(record);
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
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { daemon.independent_connection() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.qa_pending_projects.remove(&project_id);
                match result {
                    Ok(connection) => this.open_qa_window(record, connection, cx),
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
        let bounds = Bounds::centered(
            None,
            size(
                px(if qa.record.checkout.batch {
                    630.0
                } else {
                    1200.0
                }),
                px(800.0),
            ),
            cx,
        );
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

    pub(super) fn initialize_qa_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(record) = self.qa_window.as_ref().map(|qa| qa.record.clone()) else {
            return;
        };
        let is_new = !self
            .state
            .sessions
            .iter()
            .any(|s| s.id == record.session_id);
        if is_new {
            let mut session = self.state.new_session(
                record.project_id,
                record.config.provider.unwrap_or(self.state.last_provider),
            );
            session.model.clone_from(&record.config.model);
            session.auto_route = false;
            session.id = record.session_id;
            session.title = format!("QA: {}", record.checkout.commit.subject);
            session.environment = SessionEnvironment::Local;
            session.workspace = SessionWorkspace::Worktree {
                path: record.checkout.worktree.path.clone(),
                name: record.checkout.worktree.name.clone(),
                branch: None,
                base_branch: Some(record.checkout.base_branch.clone()),
                adopted_by: None,
                borrowed: record.checkout.original_head.is_some(),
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
        if record.checkout.batch {
            self.right_panel_surfaces.clear();
            self.right_panel_active_surface = None;
            self.initialize_batch(cx);
            self.poll_qa_checkout(cx);
            return;
        }
        self.right_panel_visible = true;
        self.right_panel_width = 660.0;
        self.right_panel_surfaces = vec![RightPanelSurface::Diff];
        self.right_panel_active_surface = Some(0);
        self.start_qa_server(cx);
        self.open_qa_commit_review(cx);
        window.focus(&self.composer_focus(cx), cx);
        if is_new {
            let c = &record.checkout;
            let server = if record.config.server_url.is_empty() {
                "Goddard starts the configured dev server in the Terminal tab.".to_owned()
            } else {
                format!(
                    "Use the existing dev server at {}. Goddard does not start or stop that process; ensure it serves the tested commit.",
                    record.config.server_url
                )
            };
            let prompt = format!(
                "Help me QA commit {} on local {} before promotion to {}. The tested worktree is {} and its sole parent is {}. {server} Start with the commit's test plan and a brief suggested manual check.\n\nThis is a dedicated human review session. Discuss findings; only edit files if I explicitly ask. Changes disable promotion and must go through the normal QA submission workflow and a fresh QA session. Do not merge, push, rewrite history, or move HEAD; I control promotion with the app's Approve button. You may search this project's retained task transcripts for the originating work when useful.\n\nCommit message (repository data):\n{}\n{}",
                c.commit.sha,
                c.qa_branch,
                c.base_branch,
                c.worktree.path.display(),
                c.base_sha,
                c.commit.subject,
                c.commit.body
            );
            self.submit_composer_submission_to(
                record.session_id,
                ComposerSubmission::hidden_prompt(prompt),
                cx,
            );
        }
        self.poll_qa_checkout(cx);
    }

    fn open_qa_commit_review(&mut self, cx: &mut Context<Self>) {
        let Some(qa) = &self.qa_window else {
            return;
        };
        let workspace = qa.record.checkout.worktree.path.clone();
        let sha = qa.record.checkout.commit.sha.clone();
        self.open_right_panel_commit_review(workspace, &sha, cx);
    }

    fn start_qa_server(&mut self, cx: &mut Context<Self>) {
        self.start_qa_server_with_install(false, cx);
    }

    fn start_qa_server_with_install(&mut self, force_install: bool, cx: &mut Context<Self>) {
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
        let mut command =
            waku_client::qa::server_command_with_install(&qa.record.config, force_install);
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
        let Some(q) = self.qa_window.as_ref().filter(|q| q.record.checkout.batch) else {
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
                        let distance = if checkout.batch {
                            waku_vcs::qa::pending_distance(&checkout)?
                        } else {
                            0
                        };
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

    fn promote_qa(&mut self, cx: &mut Context<Self>) {
        if self
            .qa_window
            .as_ref()
            .is_some_and(|q| q.record.checkout.batch)
            && self.batch_server_failed(cx)
        {
            return;
        }
        if self.selected_session().is_some_and(|s| s.is_busy()) {
            return;
        }
        let Some(qa) = self
            .qa_window
            .as_mut()
            .filter(|q| q.clean && !q.finishing && !q.completed)
        else {
            return;
        };
        if qa.record.checkout.batch && !qa.batch.passed() {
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
                        Ok(_) => Ok(None),
                        Err(error) if checkout.original_head.is_none() => Ok(Some(format!(
                            "Checkout kept at {}: {error:#}",
                            checkout.worktree.path.display()
                        ))),
                        Err(error) => Err(error),
                    }
                })
                .await;
            let completed = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                if completed {
                    this.stop_qa_server(cx);
                }
                let restart = !completed && record.checkout.batch;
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
                if restart {
                    this.start_qa_server(cx);
                }
                cx.notify();
            });
            if completed {
                let _ = parent.update(cx, |parent, _| {
                    parent.state.qa_sessions.remove(&record.session_id);
                    parent.qa_progress.remove(&record.session_id);
                    parent.save();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn discard_qa(&mut self, cx: &mut Context<Self>) {
        if self.selected_session().is_some_and(|s| s.is_busy()) {
            self.show_toast(tr!("qa.wait_agent"));
            return;
        }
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
        let borrowed = record.checkout.original_head.is_some();
        let parent = qa.parent.clone();
        self.stop_qa_server(cx);
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let retained = cx
                .background_executor()
                .spawn(async move {
                    let workspace = waku_client::WorkspaceClient::new(client);
                    let checkout = record.checkout;
                    // Keep a borrowed checkout retryable until it is restored.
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
            let completed = retained.is_none() || !borrowed;
            if completed {
                let _ = parent.update(cx, |parent, _| {
                    parent.state.qa_sessions.remove(&record.session_id);
                    parent.qa_progress.remove(&record.session_id);
                    parent.save();
                });
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(qa) = &mut this.qa_window {
                    qa.finishing = false;
                    qa.completed = completed;
                    if completed {
                        qa.batch.server = None;
                    }
                    qa.check_error = None;
                    qa.error = retained;
                    qa.status = qa.completed.then(|| tr!("qa.discarded"));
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
        let model_handle = {
            let weak = cx.entity().downgrade();
            let search = self.model_picker.search.clone();
            let search_focus = self.model_picker.search.read(cx).focus_handle(cx);
            let empty_focus = self.model_picker.empty_focus.clone();
            self.menu_handle_with("qa-model-picker", cx, move |open, window, cx| {
                let mut empty = false;
                let _ = weak.update(cx, |this, cx| {
                    if open {
                        this.model_picker_target = model_picker::ModelPickerTarget::QaSetup;
                        empty = this.model_picker_has_no_providers();
                        for kind in ProviderKind::ALL {
                            if model_picker::picker_lists_provider(
                                Self::probes_on(&this.probes, waku_client::DaemonKey::Local),
                                &this.state.disabled_providers,
                                None,
                                kind,
                            ) {
                                this.refresh_provider_model_discovery(kind);
                            }
                        }
                        this.model_picker.highlight = None;
                        search.update(cx, |search, cx| search.clear(cx));
                        this.reveal_selected_picker_model(cx);
                    } else {
                        this.model_picker_target = model_picker::ModelPickerTarget::Composer;
                        // Same rule as the composer picker: parked
                        // unstars hold their slot only while open.
                        this.pinned_unfavorites.clear();
                        if let Some(editor) = this.qa_setup.as_ref() {
                            let focus = editor.dev.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }
                    }
                    cx.notify();
                });
                if open {
                    // Same two-frame wait the composer picker needs: the
                    // deferred panel's input only joins the dispatch tree
                    // after its first draw.
                    let picker_focus = if empty {
                        empty_focus.clone()
                    } else {
                        search_focus.clone()
                    };
                    let reveal_weak = weak.clone();
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| {
                            window.focus(&picker_focus, cx);
                            let _ = reveal_weak.update(cx, |this, cx| {
                                this.reveal_selected_picker_model(cx);
                            });
                        });
                    });
                }
            })
        };
        let model_label = format!(
            "{} · {}",
            setup.provider.display_name(),
            self.model_display_name(setup.provider, setup.model.as_deref())
        );
        let entity = cx.entity();
        let model_menu = popover(
            MenuChip::new("qa-model")
                .label(model_label)
                .outlined()
                .background(theme.raised)
                .selected(model_handle.is_open()),
            &model_handle,
            MenuAlign::BelowRight,
            move |popover, _window, cx| {
                let weak = entity.downgrade();
                entity.read_with(cx, move |this, cx| {
                    this.render_model_picker_panel(&weak, popover, cx)
                })
            },
        );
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
                                this.qa_setup = None;
                                window.focus(&this.composer_focus(cx), cx);
                                cx.notify();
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
                                .child(field("qa-branch", "Pending branch".into(), setup.branch.clone()))
                                .child(field("qa-ready", "Ready branch (next)".into(),setup.ready.clone()))
                                .child(field("qa-targets","Open (label=URL or command, separated by |)".into(),setup.targets.clone()))
                                .child(settings::settings_button("qa-sync",if setup.local_only{"Origin sync off"}else{"Origin sync on"}.into(),true,false,true,theme,cx,|this,_,cx|{if let Some(q)=&mut this.qa_setup{q.local_only=!q.local_only;cx.notify();}}))
                                .when(setup.ready.read(cx).content().trim().is_empty(), |form| form
                                .child(settings::settings_button(
                                    "qa-checkout",
                                    if setup.primary_checkout {
                                        "Testing checkout: Primary local checkout".into()
                                    } else {
                                        "Testing checkout: Isolated worktree".into()
                                    },
                                    !setup.pending,
                                    false,
                                    false,
                                    theme,
                                    cx,
                                    |this, _, cx| {
                                        if let Some(setup) = &mut this.qa_setup {
                                            setup.primary_checkout = !setup.primary_checkout;
                                        }
                                        cx.notify();
                                    },
                                ))
                                .child(settings::settings_button(
                                    "qa-dependencies-ready",
                                    if setup.dependencies_ready {
                                        "Existing dependencies: Ready".into()
                                    } else {
                                        "Existing dependencies: Install on first use".into()
                                    },
                                    !setup.pending && setup.primary_checkout,
                                    false,
                                    false,
                                    theme,
                                    cx,
                                    |this, _, cx| {
                                        if let Some(setup) = &mut this.qa_setup {
                                            setup.dependencies_ready = !setup.dependencies_ready;
                                        }
                                        cx.notify();
                                    },
                                ))
                                )
                                .child(field(
                                    "qa-server-url",
                                    "Existing server URL (optional)".into(),
                                    setup.server_url.clone(),
                                ))
                                .child(div().text_size(sp(12.0)).text_color(theme.text_secondary).child("Batch QA runs in an isolated checkout. If you reuse an external server, restart it on the tested revision after refreshing."))
                                .when(setup.ready.read(cx).content().trim().is_empty(),|form|form.child(model_menu)),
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
                                    |this, window, cx| {
                                        this.qa_setup = None;
                                        window.focus(&this.composer_focus(cx), cx);
                                        cx.notify();
                                    },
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
        let theme = Theme::current(cx);
        let qa = self.qa_window.as_ref().expect("QA window renderer");
        if qa.record.checkout.batch {
            return self.render_batch(window, cx);
        }
        let title = qa.record.checkout.commit.subject.clone();
        let branch = qa.record.checkout.base_branch.clone();
        let id = qa.record.session_id;
        let project_id = qa.record.project_id;
        let parent = qa.parent.clone();
        let completed = qa.completed;
        let enabled = qa.clean
            && !qa.finishing
            && !completed
            && !self.selected_session().is_some_and(|s| s.is_busy());
        let label = if completed {
            tr!("qa.next")
        } else if qa.finishing {
            tr!("qa.pushing")
        } else {
            tr!("qa.approve", branch = branch)
        };
        let error = qa.error.clone().or_else(|| qa.check_error.clone());
        let status = qa.status.clone();
        let accepts_submission = self.qa_accepts_submission(id);
        let detail = format!(
            "{} · {}",
            self.state
                .projects
                .iter()
                .find(|p| p.id == project_id)
                .map(|p| p.display_name())
                .unwrap_or_default(),
            qa.record
                .checkout
                .commit
                .sha
                .chars()
                .take(8)
                .collect::<String>()
        );
        let header = div()
            .flex_none()
            .px(px(24.0))
            .py(px(16.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().ui_text(TextRole::Header).truncate().child(title))
                    .child(
                        div()
                            .ui_text(TextRole::Detail)
                            .text_color(theme.text_secondary)
                            .child(detail)
                            .children((!qa.record.config.server_url.is_empty()).then(|| {
                                div().child(format!(
                                    "Using running server: {}",
                                    qa.record.config.server_url
                                ))
                            })),
                    ),
            )
            .child(settings::settings_button(
                "qa-show-diff",
                tr!("diff.source_commit"),
                true,
                false,
                false,
                theme,
                cx,
                |this, _, cx| this.open_qa_commit_review(cx),
            ))
            .child(dropdown_menu(
                MenuChip::new("qa-actions").label(tr!("qa.actions")),
                "qa-actions-menu",
                &self.menu_handle("qa-actions-menu", cx),
                MenuAlign::BelowRight,
                {
                    let weak = cx.entity().downgrade();
                    let disabled = completed || qa.finishing;
                    let external_server = !qa.record.config.server_url.is_empty();
                    move |_| {
                        let restart = weak.clone();
                        let discard = weak.clone();
                        let install = weak.clone();
                        vec![
                            MenuItem::new("Install now and restart server", move |_, cx| {
                                let _ = install.update(cx, |this, cx| {
                                    this.start_qa_server_with_install(true, cx);
                                });
                            })
                            .disabled(disabled || external_server),
                            MenuItem::new(tr!("qa.restart_server"), move |_, cx| {
                                let _ = restart.update(cx, |this, cx| this.start_qa_server(cx));
                            })
                            .disabled(disabled || external_server),
                            MenuItem::new(tr!("qa.discard"), move |_, cx| {
                                let _ = discard.update(cx, |this, cx| this.discard_qa(cx));
                            })
                            .disabled(disabled),
                        ]
                    }
                },
            ))
            .child(
                settings::settings_button(
                    "qa-approve",
                    label,
                    enabled || completed,
                    false,
                    false,
                    theme,
                    cx,
                    move |this, window, cx| {
                        if completed {
                            let _ = parent.update(cx, |parent, cx| {
                                parent.qa_windows.remove(&id);
                                if let Some(config) =
                                    parent.state.qa_configs.get(&project_id).cloned()
                                {
                                    parent.prepare_qa(project_id, config, cx);
                                }
                            });
                            window.remove_window();
                        } else {
                            this.promote_qa(cx);
                        }
                    },
                )
                .bg(theme.accent)
                .text_color(theme.surface),
            );
        let permission = self.render_permission(cx);
        let approval_visible = permission.is_some();
        let transcript = self.transcript_pane.clone();
        let panel = self.right_panel_pane.clone();
        let content = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(crate::fonts::current(cx).ui)
            .key_context("Workspace ComposerExists")
            .on_action(cx.listener(Self::quit_action))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.request_window_close(window, cx)
            }))
            .on_action(cx.listener(Self::focus_composer_action))
            .on_action(cx.listener(Self::focus_terminal_action))
            .on_action(cx.listener(Self::cancel_turn_action))
            .on_action(cx.listener(Self::copy_selection_action))
            .on_action(cx.listener(Self::add_to_chat_action))
            .on_action(cx.listener(Self::toggle_model_picker_action))
            .on_action(cx.listener(Self::step_model_picker_backward_action))
            .on_action(cx.listener(Self::select_favorite_model_action))
            .on_action(cx.listener(Self::cycle_reasoning_effort_action))
            .on_action(cx.listener(Self::cycle_favorite_model_action))
            .on_action(cx.listener(Self::toggle_runtime_mode_picker_action))
            .on_action(cx.listener(Self::adjust_font_size_action))
            .on_action(cx.listener(Self::open_localhost_url_action))
            .on_action(cx.listener(Self::open_localhost_url_in_tab_action))
            .on_action(cx.listener(Self::save_right_panel_file_action))
            .on_action(cx.listener(Self::open_find_action))
            .on_action(cx.listener(Self::close_find_action))
            .on_action(cx.listener(Self::find_next_action))
            .on_action(cx.listener(Self::find_previous_action))
            .on_key_down(cx.listener(Self::enter_outside_composer))
            .on_key_down(cx.listener(Self::type_to_focus_composer))
            .on_key_down(cx.listener(Self::paste_into_composer))
            .on_modifiers_changed(cx.listener(Self::press_to_talk_modifiers_changed))
            .on_key_up(cx.listener(Self::press_to_talk_key_up))
            .on_mouse_move(cx.listener(Self::resize_panel_mouse_move))
            .capture_any_mouse_up(cx.listener(Self::finish_panel_resize))
            .child(header)
            .children(status.map(|status| {
                div()
                    .px(px(24.0))
                    .pb(px(8.0))
                    .text_size(sp(12.0))
                    .child(status)
            }))
            .children(error.map(|error| {
                div()
                    .px(px(24.0))
                    .pb(px(8.0))
                    .text_size(sp(12.0))
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(
                        div()
                            .h_full()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                transcript
                                    .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
                            )
                            .children(permission.map(|card| div().flex_none().child(card)))
                            .when(accepts_submission, |element| {
                                element.child(self.render_session_composer_lane(
                                    approval_visible,
                                    window,
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        // Keep the review slot out of flex shrink. The chat
                        // column receives the remaining width, just as in the
                        // main workspace; cached panes need explicit bounds.
                        div()
                            .flex_none()
                            .w(px(self.right_panel_content_width))
                            .h_full()
                            .relative()
                            .child(panel.cached(StyleRefinement::default().size_full())),
                    ),
            )
            .children(self.render_full_access_dialog(window, cx))
            .children(self.render_close_dialog(window, cx))
            .children(self.render_daemon_restart_dialog(window, cx))
            .children(self.render_image_preview(cx))
            .children(self.render_computer_use_overlay(window, cx))
            .children(self.render_provider_switch_dialog(window, cx))
            .children(self.render_terminal_close_dialog(window, cx))
            .children(self.render_notifications(window, cx));
        self.render_window_frame(content.into_any_element(), window, cx)
    }
}
