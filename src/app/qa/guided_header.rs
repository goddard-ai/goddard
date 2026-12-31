//! Window tools shared with the legacy QA session.
use super::*;

impl Waku {
    pub(super) fn render_guided_qa_header(
        &self,
        name: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let qa = self.qa_window.as_ref().unwrap();
        let shell = qa.guided.as_ref().unwrap().clone();
        let theme = Theme::current(cx);
        let narrow = window.viewport_size().width < px(560.);
        let refresh = shell.read(cx).refresh_enabled();
        let settings = shell.read(cx).can_edit_settings();
        let open = shell.read(cx).can_open_target();
        let has_terminal = qa.terminal.is_some();
        let log = self
            .guided_target_log()
            .and_then(|path| url::Url::from_file_path(path).ok());
        let status = self.guided_dev_status().unwrap_or("Stopped");
        let status_label = format!("Dev server · {status}");
        let project = qa.record.project_id;
        let checkout = &qa.record.checkout;
        let sha = shell.read(cx).revision().to_owned();
        let short_sha: String = sha.chars().take(12).collect();
        let details = [
            format!("Pending branch  {}", checkout.qa_branch),
            format!("Ready branch  {}", checkout.base_branch),
            format!("Tested revision  {short_sha}"),
            format!("{} newer commits", qa.batch.distance),
            shell.read(cx).destination().to_owned(),
        ];
        let settings_owner = cx.entity().downgrade();
        #[cfg(target_os = "macos")]
        let weak = settings_owner.clone();
        #[cfg(target_os = "macos")]
        let pinned = qa.batch.pinned;
        let tools = {
            let shell = shell.downgrade();
            move |_: &mut App| {
                let mut items: Vec<_> = details
                    .iter()
                    .map(|detail| MenuItem::new(detail.clone(), |_, _| {}).disabled(true))
                    .collect();
                if let Some(log) = &log {
                    let log = log.clone();
                    items.push(MenuItem::new("Open target log", move |_, cx| {
                        cx.open_url(log.as_str())
                    }));
                }
                let sha = sha.clone();
                items.push(MenuItem::new("Copy tested revision", move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(sha.clone()));
                }));
                let end = shell.clone();
                items.push(
                    MenuItem::new("End session", move |_, cx| {
                        let _ = end.update(cx, |shell, cx| shell.end_session(cx));
                    })
                    .disabled(!settings),
                );
                if narrow {
                    let refresh_shell = shell.clone();
                    items.push(
                        MenuItem::new("Refresh", move |_, cx| {
                            let _ = refresh_shell.update(cx, |shell, cx| shell.refresh(cx));
                        })
                        .disabled(!refresh),
                    );
                    let settings_owner = settings_owner.clone();
                    items.push(
                        MenuItem::new("QA settings", move |window, cx| {
                            let _ = settings_owner.update(cx, |this, cx| {
                                if this
                                    .qa_window
                                    .as_ref()
                                    .and_then(|qa| qa.guided.as_ref())
                                    .is_some_and(|shell| shell.read(cx).can_edit_settings())
                                {
                                    this.begin_qa(project, true, window, cx);
                                }
                            });
                        })
                        .disabled(!settings),
                    );
                    #[cfg(target_os = "macos")]
                    {
                        let owner = weak.clone();
                        items.push(MenuItem::new(
                            if pinned {
                                "Turn off Stay on top"
                            } else {
                                "Stay on top"
                            },
                            move |window, cx| {
                                let _ = owner.update(cx, |this, cx| this.pin_qa(window, cx));
                            },
                        ));
                    }
                }
                items
            }
        };
        let menu = dropdown_menu(
            MenuChip::new("guided-qa-tools").label(if narrow { "QA tools" } else { "Details" }),
            "guided-qa-tools-menu",
            &self.menu_handle("guided-qa-tools-menu", cx),
            MenuAlign::BelowRight,
            tools,
        );
        let open_control = settings::settings_button(
            "guided-qa-open",
            "Open".into(),
            open,
            false,
            true,
            theme,
            cx,
            move |_, _, cx| shell.update(cx, |shell, cx| shell.open_target(cx)),
        );
        let mut actions = div().flex().items_center().gap(px(6.)).flex_none();
        if !narrow {
            actions = actions.child(settings::settings_button(
                "guided-qa-refresh",
                "Refresh".into(),
                refresh,
                false,
                true,
                theme,
                cx,
                |this, _, cx| {
                    if let Some(shell) = this.qa_window.as_ref().and_then(|qa| qa.guided.as_ref()) {
                        shell.update(cx, |shell, cx| shell.refresh(cx));
                    }
                },
            ));
        }
        actions = actions.child(menu);
        if !narrow {
            actions = actions.child(
                icon_button("guided-qa-settings", "icons/settings.svg", theme)
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .aria_label("QA settings")
                    .tooltip(Tooltip::text("QA settings"))
                    .when(!settings, |button| button.opacity(0.55))
                    .when(settings, |button| {
                        button.on_activation(cx, move |this, window, cx| {
                            if this
                                .qa_window
                                .as_ref()
                                .and_then(|qa| qa.guided.as_ref())
                                .is_some_and(|shell| shell.read(cx).can_edit_settings())
                            {
                                this.begin_qa(project, true, window, cx);
                            }
                        })
                    }),
            );
            #[cfg(target_os = "macos")]
            {
                let label = if pinned {
                    "Turn off Stay on top"
                } else {
                    "Stay on top"
                };
                actions = actions.child(
                    icon_button(
                        "guided-qa-pin",
                        if pinned {
                            "icons/pin-filled.svg"
                        } else {
                            "icons/pin.svg"
                        },
                        theme,
                    )
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .aria_label(label)
                    .tooltip(Tooltip::text(label))
                    .on_activation(cx, |this, window, cx| this.pin_qa(window, cx)),
                );
            }
        }
        actions = actions.child(open_control);

        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(16.))
            .py(px(12.))
            .border_b(hairline())
            .border_color(theme.border_strong)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .ui_text(TextRole::Header)
                                    .child(name.to_owned()),
                            )
                            .child(
                                div()
                                    .ui_text(TextRole::Detail)
                                    .text_color(theme.text_secondary)
                                    .child("QA session"),
                            ),
                    )
                    .child(actions),
            )
            .child(if has_terminal {
                settings::settings_button(
                    "guided-qa-dev-server",
                    status_label.clone(),
                    true,
                    false,
                    true,
                    theme,
                    cx,
                    |this, _, cx| {
                        if let Some(qa) = this.qa_window.as_mut() {
                            qa.batch.terminal = true;
                            cx.notify();
                        }
                    },
                )
                .aria_label(status_label)
                .into_any_element()
            } else {
                div()
                    .ui_text(TextRole::Detail)
                    .text_color(theme.text_secondary)
                    .child(status_label)
                    .into_any_element()
            })
            .into_any_element()
    }
}
