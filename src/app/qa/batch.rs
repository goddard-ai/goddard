use super::*;

#[path = "guided_header.rs"]
mod guided_header;
use crate::ui::ActivationExt;
use waku_vcs::qa_checks::Check;

#[derive(Default)]
pub(super) struct State {
    pub(super) server: Option<scenarios::Server>,
    pub(super) distance: usize,
    loaded: bool,
    terminal: bool,
    pinned: bool,
    checks: Vec<Check>,
    results: HashMap<String, (u64, String)>,
    reply: Option<(Check, String)>,
    running: HashSet<String>,
}
impl State {
    pub(super) fn is_terminal(&self) -> bool {
        self.terminal
    }

    pub(super) fn passed(&self) -> bool {
        self.loaded && self.checks.len() == self.results.len()
    }
    fn replace(&mut self, checks: Vec<Check>) {
        self.results
            .retain(|id, (version, _)| checks.iter().any(|c| &c.id == id && c.version == *version));
        self.checks = checks;
        self.loaded = true;
        self.distance = 0;
    }
}
pub(super) fn targets(cfg: &QaConfig) -> Vec<(String, String)> {
    let mut list = vec![];
    if !cfg.server_url.is_empty() {
        list.push(("Open in browser".into(), cfg.server_url.clone()));
    }
    for entry in cfg.open_targets.split('|') {
        if let Some((name, value)) = entry.split_once('=')
            && !value.trim().is_empty()
        {
            list.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    list
}
impl QaWindow {
    fn report_progress(&self, cx: &mut Context<Waku>) {
        let count = (self.batch.results.len(), self.batch.checks.len());
        let _ = self.parent.update(cx, |parent, cx| {
            parent.qa_progress.insert(self.record.session_id, count);
            cx.notify();
        });
    }
}

impl Waku {
    pub(super) fn show_guided_qa_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(qa) = self.qa_window.as_mut()
            && let Some(shell) = qa.guided.as_ref()
            && shell.read(cx).has_results()
        {
            qa.batch.terminal = false;
            shell.update(cx, |shell, cx| shell.open_results(window, cx));
            cx.notify();
        }
    }

    pub(super) fn batch_server_failed(&self, cx: &App) -> bool {
        self.qa_window
            .as_ref()
            .and_then(|q| q.terminal)
            .and_then(|id| self.right_panel_terminals.get(&id))
            .and_then(|view| view.read(cx).last_command_exit())
            .is_some_and(|code| code != 0)
    }
    pub(super) fn initialize_batch(&mut self, cx: &mut Context<Self>) {
        let r = self.qa_window.as_ref().unwrap().record.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let c = r.checkout;
                    let checks = waku_vcs::qa_checks::replay(
                        &c.worktree.path,
                        &c.qa_branch,
                        &c.base_sha,
                        &c.commit.sha,
                    )?;
                    let origins = targets(&r.config)
                        .iter()
                        .filter_map(|(_, target)| url::Url::parse(target).ok())
                        .filter(|u| matches!(u.scheme(), "http" | "https"))
                        .map(|u| u.origin().ascii_serialization())
                        .collect();
                    Ok::<_, anyhow::Error>((checks, scenarios::Server::start(origins)?))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(q) = this.qa_window.as_mut() else {
                    return;
                };
                match result {
                    Ok((checks, server)) => {
                        q.batch.replace(checks);
                        q.report_progress(cx);
                        q.batch.server = Some(server);
                        this.start_qa_server(cx);
                    }
                    Err(e) => q.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn run_scenario(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let Some(qa) = self.qa_window.as_mut() else {
            return;
        };
        if qa.completed || qa.finishing {
            return;
        }
        let Some(server) = &qa.batch.server else {
            return;
        };
        if !qa.batch.running.insert(id.clone()) {
            return;
        }
        let rx = server.run(name.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { rx.recv_timeout(Duration::from_secs(3)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(q) = &mut this.qa_window {
                    q.batch.running.remove(&id);
                }
                match result {
                    Ok(true) => {}
                    Ok(false) => this.show_toast("No application is connected."),
                    Err(_) => {
                        this.show_toast(format!("No connected application acknowledged {name}."))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh_batch(&mut self, cx: &mut Context<Self>) {
        let Some(q) = self
            .qa_window
            .as_mut()
            .filter(|q| !q.finishing && q.batch.loaded && q.batch.distance > 0)
        else {
            return;
        };
        q.finishing = true;
        q.clean = false;
        let checkout = q.record.checkout.clone();
        self.stop_qa_server(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { waku_vcs::qa::refresh(checkout) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(q) = &mut this.qa_window else { return };
                q.finishing = false;
                match result {
                    Ok((checkout, checks)) => {
                        q.record.checkout = checkout;
                        q.batch.replace(checks);
                        q.report_progress(cx);
                        q.error = None;
                        let r = q.record.clone();
                        let _ = q.parent.update(cx, |parent, _| {
                            parent.state.qa_sessions.insert(r.session_id, r);
                            parent.save();
                        });
                    }
                    Err(e) => q.error = Some(format!("{e:#}")),
                }
                this.start_qa_server(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn launch_target(&mut self, value: &str, cx: &mut Context<Self>) {
        if self
            .qa_window
            .as_ref()
            .is_none_or(|q| q.finishing || q.completed)
        {
            return;
        }
        if value.starts_with("http://") || value.starts_with("https://") {
            cx.open_url(value);
            return;
        }
        let Some(q) = &self.qa_window else { return };
        let Some(server) = &q.batch.server else {
            return;
        };
        let url = server.url.clone();
        let cwd = q.record.checkout.worktree.path.clone();
        let cmd = value.to_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    #[cfg(unix)]
                    let (shell, flag) = ("/bin/sh", "-c");
                    #[cfg(windows)]
                    let (shell, flag) = ("cmd", "/C");
                    let mut process = std::process::Command::new(shell);
                    if let Some(path) = crate::command_env::executable_search_path() {
                        process.env("PATH", path);
                    }
                    process
                        .args([flag, &cmd])
                        .current_dir(cwd)
                        .env("GODDARD_QA_WS_URL", url)
                        .status()
                })
                .await;
            if !result.is_ok_and(|s| s.success()) {
                let _ = this.update(cx, |this, _| this.show_toast("QA launch command failed"));
            }
        })
        .detach();
    }
    pub(in crate::app) fn qa_boss_message(
        &mut self,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        let q = self.qa_window.as_mut().unwrap();
        let c = &q.record.checkout;
        let context = if let Some((check, revision)) = q.batch.reply.take() {
            format!(
                "Check {} at {}: {}\nRelated commits: {}",
                check.id,
                revision,
                check.text,
                check.commits.join(", ")
            )
        } else {
            format!("Snapshot {}", c.commit.sha)
        };
        submission.prompt = format!(
            "QA session {} for project {} ({})\n{}\n\n{}",
            q.record.session_id, q.record.project_id, c.qa_branch, context, submission.prompt
        );
        let session = q.record.session_id;
        self.submit_routed_boss_chat(waku_client::DaemonKey::Local, session, submission, cx);
    }
    #[cfg(target_os = "macos")]
    fn pin_qa(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = crate::platform::native_window_handle(window)
            && let raw_window_handle::RawWindowHandle::AppKit(handle) = handle.as_raw()
        {
            // The view is owned by the current GPUI window on AppKit's main thread.
            let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
            if let Some(native) = view.window()
                && let Some(q) = self.qa_window.as_mut()
            {
                q.batch.pinned = !q.batch.pinned;
                native.setLevel(if q.batch.pinned { 3 } else { 0 });
                cx.notify();
            }
        }
    }
    pub(super) fn render_batch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = Theme::current(cx);
        let q = self.qa_window.as_ref().unwrap();
        let r = &q.record;
        let c = &r.checkout;
        let b = &q.batch;
        let name = self
            .state
            .projects
            .iter()
            .find(|p| p.id == r.project_id)
            .map(|p| p.display_name())
            .unwrap_or_default();
        let tool = |id: &'static str, path: &'static str, label: String| {
            icon_button(id, path, t)
                .tab_index(0)
                .focus_visible(|s| s.bg(t.focus_highlight()))
                .aria_label(label.clone())
                .tooltip(Tooltip::text(label))
        };
        let button = |id: &'static str,
                      label: &str,
                      enabled: bool,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            settings::settings_button(id, label.into(), enabled, false, true, t, cx, f)
        };
        let mut root = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.surface)
            .text_color(t.text)
            .font_family(crate::fonts::current(cx).ui)
            .text_size(sp(14.));
        let bar = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(6.))
            .px(px(16.))
            .py(px(12.))
            .border_b(hairline())
            .border_color(t.border_strong);
        if b.terminal {
            let back = tool(
                "qa-back",
                "icons/arrow-left.svg",
                if q.guided.is_some() {
                    "Back to QA session"
                } else {
                    "Back to checklist"
                }
                .into(),
            )
            .on_activation(cx, |this, window, cx| {
                let qa = this.qa_window.as_mut().unwrap();
                qa.batch.terminal = false;
                if let Some(shell) = qa.guided.as_ref() {
                    shell.update(cx, |shell, cx| shell.focus_content(window, cx));
                }
                cx.notify()
            });
            let panel = self.right_panel_pane.clone();
            root = root
                .child(bar.child(back).child("Dev server"))
                .child(panel.cached(StyleRefinement::default().flex_1().min_h_0().w_full()));
            return self.render_window_frame(root.into_any_element(), window, cx);
        }
        if let Some(shell) = q.guided.clone() {
            let header = self.render_guided_qa_header(&name, window, cx);
            let content = root
                .id("guided-qa-window")
                .on_key_down(guided_shell::navigate_tab)
                .child(header)
                .child(shell)
                .children(self.render_qa_setup(cx))
                .children(self.render_close_dialog(window, cx))
                .children(self.render_notifications(window, cx));
            return self.render_window_frame(content.into_any_element(), window, cx);
        }
        let mut header = bar.child(
            div()
                .flex_1()
                .truncate()
                .child(format!("{name}   QA session")),
        );
        if q.terminal.is_some() {
            header = header.child(
                tool("qa-term", "icons/terminal.svg", "Dev server".into()).on_activation(
                    cx,
                    |this, _, cx| {
                        this.qa_window.as_mut().unwrap().batch.terminal = true;
                        cx.notify()
                    },
                ),
            );
        }
        let refresh = tool(
            "qa-refresh",
            "icons/rotate-cw.svg",
            format!("Update to latest pending changes ({} commits)", b.distance),
        );
        header = header.child(if b.distance > 0 && !q.finishing {
            refresh
                .relative()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .size(px(6.))
                        .rounded_full()
                        .bg(t.accent),
                )
                .on_activation(cx, |this, _, cx| this.refresh_batch(cx))
        } else {
            refresh.opacity(0.4)
        });
        let details = [
            format!("Pending   {}", c.qa_branch),
            format!("Ready   {}", c.base_branch),
            format!("Snapshot   {}", c.commit.short_sha),
            format!("{} newer commits", b.distance),
        ];
        let weak = cx.entity().downgrade();
        header = header.child(dropdown_menu(
            MenuChip::new("qa-info")
                .icon("icons/info.svg", t.text_secondary)
                .tooltip("Session details"),
            "qa-info-menu",
            &self.menu_handle("qa-info-menu", cx),
            MenuAlign::BelowRight,
            move |_| {
                let mut items: Vec<_> = details
                    .iter()
                    .map(|label| MenuItem::new(label.clone(), |_, _| {}).disabled(true))
                    .collect();
                let weak = weak.clone();
                items.push(MenuItem::new("End session", move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.discard_qa(cx));
                }));
                items
            },
        ));
        let project = r.project_id;
        header = header.child(
            tool("qa-settings", "icons/settings.svg", "QA settings".into())
                .on_activation(cx, move |this, w, cx| this.begin_qa(project, true, w, cx)),
        );
        #[cfg(target_os = "macos")]
        {
            header = header.child(
                tool(
                    "qa-pin",
                    if b.pinned {
                        "icons/pin-filled.svg"
                    } else {
                        "icons/pin.svg"
                    },
                    "Stay on top".into(),
                )
                .on_activation(cx, |this, w, cx| this.pin_qa(w, cx)),
            );
        }
        let list = targets(&r.config);
        if let Some((_, first)) = list.first() {
            let first = first.clone();
            header = header.child(settings::settings_button(
                "qa-open",
                "Open".into(),
                b.loaded && !q.finishing,
                false,
                true,
                t,
                cx,
                move |this, _, cx| this.launch_target(&first, cx),
            ));
            if list.len() > 1 {
                let weak = cx.entity().downgrade();
                header = header.child(dropdown_menu(
                    MenuChip::new("qa-more")
                        .icon("icons/chevron-down.svg", t.text_secondary)
                        .tooltip("Open target"),
                    "qa-more-menu",
                    &self.menu_handle("qa-more-menu", cx),
                    MenuAlign::BelowRight,
                    move |_| {
                        list.iter()
                            .map(|(name, cmd)| {
                                let cmd = cmd.clone();
                                let weak = weak.clone();
                                MenuItem::new(name.clone(), move |_, cx| {
                                    let _ =
                                        weak.update(cx, |this, cx| this.launch_target(&cmd, cx));
                                })
                            })
                            .collect()
                    },
                ));
            }
        }
        let mut body = div()
            .id("qa-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(22.))
            .py(px(16.));
        let total = b.checks.len();
        let passed = b.results.len();
        body = body
            .child(
                div()
                    .flex()
                    .child(div().flex_1().ui_text(TextRole::Header).child("Checklist"))
                    .child(format!("{passed} of {total} passed")),
            )
            .child(
                div().my(px(12.)).h(px(5.)).bg(t.border_strong).child(
                    div()
                        .h_full()
                        .bg(t.accent)
                        .w(gpui::relative(passed as f32 / total.max(1) as f32)),
                ),
            );
        let mut groups: Vec<&str> = vec![];
        for check in &b.checks {
            if !groups.contains(&check.group.as_str()) {
                groups.push(&check.group)
            }
        }
        for group in groups {
            let rows: Vec<_> = b.checks.iter().filter(|c| c.group == group).collect();
            let done = rows
                .iter()
                .filter(|c| b.results.contains_key(&c.id))
                .count();
            body = body.child(
                div()
                    .mt(px(14.))
                    .ui_text(TextRole::Action)
                    .child(format!("{group}    {done}/{}", rows.len())),
            );
            for check in rows {
                let id = check.id.clone();
                let done = b.results.contains_key(&id);
                let version = check.version;
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(8.))
                    .child(
                        icon_button(
                            SharedString::from(format!("qa-check-{id}")),
                            if done {
                                "icons/circle-check.svg"
                            } else {
                                "icons/square.svg"
                            },
                            t,
                        )
                        .aria_label(format!(
                            "{}: {}",
                            if done { "Passed" } else { "Mark passed" },
                            check.text
                        ))
                        .tab_index(0)
                        .focus_visible(|s| s.bg(t.focus_highlight()))
                        .on_activation(cx, move |this, _, cx| {
                            let q = this.qa_window.as_mut().unwrap();
                            if !q.finishing && !q.completed && q.batch.results.remove(&id).is_none()
                            {
                                q.batch.results.insert(
                                    id.clone(),
                                    (version, q.record.checkout.commit.sha.clone()),
                                );
                            }
                            q.report_progress(cx);
                            cx.notify()
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(if done { t.text_secondary } else { t.text })
                            .child(check.text.clone()),
                    );
                if let Some(name) = check.scenario.clone() {
                    let id = check.id.clone();
                    row = row.child(settings::settings_button(
                        SharedString::from(format!("run-{id}")),
                        if b.running.contains(&id) {
                            "Running…"
                        } else {
                            "Run"
                        }
                        .into(),
                        !b.running.contains(&id) && !q.finishing,
                        false,
                        true,
                        t,
                        cx,
                        move |this, _, cx| this.run_scenario(id.clone(), name.clone(), cx),
                    ));
                }
                let check = check.clone();
                body = body.child(row.child(settings::settings_button(
                    SharedString::from(format!("reply-{}", check.id)),
                    "Reply".into(),
                    !q.finishing,
                    false,
                    true,
                    t,
                    cx,
                    move |this, w, cx| {
                        let q = this.qa_window.as_mut().unwrap();
                        q.batch.reply = Some((check.clone(), q.record.checkout.commit.sha.clone()));
                        w.focus(&this.composer_focus(cx), cx);
                        cx.notify()
                    },
                )));
            }
        }
        root = root.child(header).child(body);
        if let Some(error) = q.error.clone().or_else(|| q.check_error.clone()) {
            root = root.child(div().px(px(18.)).text_color(t.danger).child(error));
        }
        if q.completed {
            root = root.child(q.status.clone().unwrap_or_else(|| "Session ended".into()));
        } else {
            if self.batch_server_failed(cx) {
                root=root.child(div().px(px(18.)).text_color(t.danger).child("Dev command failed. Check the terminal and save the corrected command in Settings."));
            }
            if b.passed() {
                root = root.child(settings::settings_button(
                    "qa-promote",
                    format!("Promote to {}", c.base_branch),
                    q.clean && !q.finishing && !self.batch_server_failed(cx),
                    false,
                    false,
                    t,
                    cx,
                    |this, _, cx| this.promote_qa(cx),
                ));
            }
            if let Some((check, _)) = &b.reply {
                root = root.child(
                    div()
                        .flex()
                        .px(px(18.))
                        .child(div().flex_1().truncate().child(check.text.clone()))
                        .child(button("qa-clear", "Remove", true, cx, |this, _, cx| {
                            this.qa_window.as_mut().unwrap().batch.reply = None;
                            cx.notify()
                        })),
                );
            }
            root = root.child(self.render_session_composer_lane(false, window, cx));
        }
        let content = root
            .children(self.render_qa_setup(cx))
            .children(self.render_close_dialog(window, cx))
            .children(self.render_notifications(window, cx));
        self.render_window_frame(content.into_any_element(), window, cx)
    }
}

impl Waku {
    pub(in crate::app) fn watch_qa_counts(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut cache = HashMap::new();
            loop {
                let Ok(projects) = this.update(cx, |this, _| {
                    this.state
                        .projects
                        .iter()
                        .filter_map(|p| {
                            let cfg = this.state.qa_configs.get(&p.id)?;
                            (this.state.qa_sessions_enabled && !cfg.ready_branch.is_empty()).then(
                                || {
                                    (
                                        p.id,
                                        p.path.clone(),
                                        cfg.ready_branch.clone(),
                                        cfg.branch.clone(),
                                    )
                                },
                            )
                        })
                        .collect::<Vec<_>>()
                }) else {
                    break;
                };
                let (next, counts) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut counts = HashMap::new();
                        for (id, path, ready, pending) in projects {
                            let Ok(key) = waku_vcs::qa_checks::tips(&path, &ready, &pending) else {
                                continue;
                            };
                            if let Some((old, n)) = cache.get(&id)
                                && *old == key
                            {
                                counts.insert(id, *n);
                                continue;
                            }
                            if let Ok(count) = waku_vcs::qa_checks::count(&path, &ready, &pending) {
                                cache.insert(id, (key, count));
                                counts.insert(id, count);
                            }
                        }
                        (cache, counts)
                    })
                    .await;
                cache = next;
                if this
                    .update(cx, |this, cx| {
                        if counts != this.qa_counts {
                            this.qa_counts = counts;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_preserves_only_passes_for_the_same_check_version() {
        let check = |id: &str, version| Check {
            id: id.into(),
            group: "Uploads".into(),
            text: "Upload".into(),
            scenario: None,
            title: None,
            prerequisites: Vec::new(),
            verification_paths: None,
            version,
            commits: vec![],
        };
        let mut state = State::default();
        state.replace(vec![
            check("same", 1),
            check("retest", 1),
            check("removed", 1),
        ]);
        for c in &state.checks {
            state
                .results
                .insert(c.id.clone(), (c.version, "first".into()));
        }
        assert!(state.passed());
        state.replace(vec![check("same", 1), check("retest", 2), check("new", 1)]);
        assert!(!state.passed());
        assert_eq!(
            state.results,
            HashMap::from([("same".into(), (1, "first".into()))])
        );
    }
}
