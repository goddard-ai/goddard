//! Boss and employee rows for the sidebar and related surfaces.

use super::*;
use crate::ui::style::{DesktopStyle, NavigationRow, SidebarRowStyle, TextRole};

impl Waku {
    pub(in crate::app) fn render_boss_sidebar_row(
        &self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.boss_ui.states.get(&key) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let status_indicator = state
            .session_id
            .and_then(|id| self.state.sessions.iter().find(|session| session.id == id))
            .and_then(|session| self.session_status_indicator(session, &theme));
        // A live deliverable preview page owns the selection — its sidebar
        // row already wears the armed highlight — so the boss chat it covers
        // renders unselected even though its session is still the landing
        // underneath the page.
        let covered = self
            .live_deliverable_page()
            .is_some_and(|(page_key, _)| page_key == key);
        let selected = !covered
            && state.session_id.is_some_and(|id| {
                sidebar::sidebar_session_selected(
                    self.state.selected_session,
                    self.pending_session_activation
                        .map(|pending| pending.session_id),
                    id,
                )
            });
        let speech_visible = self.last_speech_key == Some(key)
            && (!self.last_speech_clips.is_empty()
                || self.speech_playback_key == Some(key)
                || self
                    .speech_clip_queue
                    .iter()
                    .any(|(queued, _)| *queued == key));
        let speech_playing = speech_visible
            && self.speech_playback_key == Some(key)
            && self
                .voice_briefing_playback
                .is_some_and(|playback| playback.playing);
        let speech_paused = speech_visible
            && self.speech_playback_key == Some(key)
            && self
                .voice_briefing_playback
                .is_some_and(|playback| !playback.playing);
        let machine_name = match key {
            DaemonKey::Local => None,
            DaemonKey::Remote(host) => self.remote_host_name(host),
        };
        let subtitle = machine_name.map_or_else(
            || tr!("boss.group"),
            |name| format!("{} · {name}", tr!("boss.group")),
        );
        // The row drags like a task row once the boss chat exists — the
        // reference names its session, so an unopened chat has nothing to
        // carry.
        let session_drag = state
            .session_id
            .map(|session_id| composer::SidebarSessionDrag {
                session_id,
                title: SharedString::from(state.identity.name.clone()),
            });
        let row_group = SharedString::from(format!("boss-sidebar-row-{key:?}"));
        div()
            .id(format!("boss-{key:?}"))
            .group(row_group.clone())
            .tab_index(0)
            .h(px(NavigationRow::IDENTITY.height(self.state.ui_font_size)))
            .w_full()
            .pl(px(6.0 + sidebar::SIDEBAR_ROW_HIGHLIGHT_OUTSET))
            .pr(px(sidebar::SIDEBAR_ROW_PADDING))
            .flex()
            .items_center()
            .gap(px(NavigationRow::AVATAR_GAP))
            .rounded(px(6.0))
            .cursor_pointer()
            .sidebar_selection(&theme, selected, false)
            .on_activation(cx, move |this, _, cx| this.chat_with_boss(key, cx))
            .when_some(session_drag, |row, drag| {
                row.on_drag(drag, |drag, _, _, cx| {
                    cx.new(|_| composer::SidebarDragChipView {
                        title: drag.title.clone(),
                        icon: crate::input::ATOM_SESSION_ICON,
                    })
                })
            })
            .child(self.boss_avatar_animated(&state.identity, NavigationRow::AVATAR, cx))
            .child(boss_sidebar_label(
                state.identity.name.clone(),
                subtitle,
                None,
                None,
                false,
                &theme,
                None,
                None,
                None,
            ))
            .when(speech_visible, |row| {
                let label = if speech_playing {
                    tr!("boss.pause_voice")
                } else if speech_paused {
                    tr!("boss.resume_voice")
                } else {
                    tr!("boss.replay_voice")
                };
                row.child(
                    div()
                        .id(format!("boss-voice-transport-{key:?}"))
                        .tab_index(0)
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.overlay))
                        .aria_label(label.clone())
                        .tooltip(Tooltip::text(label))
                        .on_activation(cx, move |this, _, cx| {
                            this.toggle_boss_speech_transport(key, cx)
                        })
                        .child(icon(
                            if speech_playing {
                                "icons/pause.svg"
                            } else if speech_paused {
                                "icons/play.svg"
                            } else {
                                "icons/rotate-cw.svg"
                            },
                            13.0,
                            theme.text_secondary,
                        )),
                )
            })
            .children(self.remote_host_settings_button(key, "boss", row_group.clone(), &theme, cx))
            .child(
                div()
                    .id(format!("boss-brain-{key:?}"))
                    .debug_selector(|| format!("boss-brain-{key:?}"))
                    .tab_index(0)
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex_shrink_0()
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover(row_group, |style| style.opacity(1.0))
                    .focus_visible(|style| style.opacity(1.0).bg(theme.focus_highlight()))
                    .hover(|style| style.bg(theme.overlay))
                    .aria_label(tr!("boss.brain_label"))
                    .tooltip(Tooltip::text(tr!("boss.brain_label")))
                    .on_activation(cx, move |this, window, cx| {
                        let section = this
                            .boss_ui
                            .last_section
                            .get(&key)
                            .copied()
                            .unwrap_or(BossTab::Memory);
                        this.open_boss_page(key, section, window, cx)
                    })
                    .child(icon("icons/brain.svg", 14.0, theme.text_secondary)),
            )
            .when_some(status_indicator, |row, indicator| {
                row.child(
                    Waku::sidebar_status_slot(indicator)
                        .debug_selector(|| format!("boss-sidebar-status-{key:?}")),
                )
            })
            .into_any_element()
    }
    /// The pending marker a queued employee's row and summon card wear
    /// instead of the shell session's status — an unstarted shell reads
    /// Idle, which is the finished look the queue exists to avoid. The
    /// tooltip carries the wait reason the scheduler recorded on the
    /// ticket. `slot` disambiguates the element id when the same employee
    /// shows on two surfaces at once. `None` for employees not queued.
    pub(in crate::app) fn boss_queued_indicator(
        &self,
        session_id: Uuid,
        slot: &str,
        theme: &Theme,
    ) -> Option<AnyElement> {
        let detail = self.boss_ui.queued.get(&session_id)?;
        Some(
            div()
                .id(SharedString::from(format!(
                    "boss-queued-{slot}-{session_id}"
                )))
                .flex_none()
                .size(px(12.0))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(Tooltip::text(format!(
                    "{} · {}",
                    tr!("boss.goals_status_queued"),
                    detail
                )))
                .child(icon("icons/hourglass.svg", 12.0, theme.text_secondary))
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_boss_request_row(
        &self,
        id: Uuid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.selected_session().filter(|session| session.id == id) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        div()
            .id(format!("boss-request-row-{id}"))
            .debug_selector(|| format!("boss-request-row-{id}"))
            .tab_index(0)
            .h(px(NavigationRow::STANDARD.height(self.state.ui_font_size)))
            .w_full()
            .pl(px(sidebar::SIDEBAR_GROUP_CHILD_PADDING - 2.0))
            .pr(px(sidebar::SIDEBAR_ROW_PADDING))
            .flex()
            .items_center()
            .gap(px(NavigationRow::AVATAR_GAP))
            .rounded(px(9.0))
            .cursor_pointer()
            .sidebar_selection(&theme, true, false)
            .on_activation(cx, move |this, _, cx| this.select_session(id, cx))
            .child(
                div()
                    .flex_none()
                    .size(px(NavigationRow::AVATAR))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/message-square.svg", 16.0, theme.text_secondary)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .ui_text(TextRole::RowTitle)
                    .text_color(theme.text)
                    .child(session.display_title().to_owned()),
            )
            .when_some(
                self.session_status_indicator(session, &theme),
                |row, status| row.child(Waku::sidebar_status_slot(status)),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_boss_employee_row(
        &self,
        id: Uuid,
        group_alt: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(identity) = self.boss_ui.identities.get(&id) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let session = self.state.sessions.iter().find(|session| session.id == id);
        let attention_unread = self.boss_ui.attention.contains(&id);
        // A queued employee wins over the session indicator — a requeued
        // employee's shell can still carry its last turn's verdict marker,
        // which would read as finished over the pending state.
        let status_indicator = self
            .boss_queued_indicator(id, "sidebar", &theme)
            .or_else(|| session.and_then(|session| self.session_status_indicator(session, &theme)))
            .or_else(|| {
                self.boss_ui.dispatching.contains(&id).then(|| {
                    motion::spin_slow(icon("icons/loader-circle.svg", 12.0, theme.text_secondary))
                })
            });
        let selected = sidebar::sidebar_session_selected(
            self.state.selected_session,
            self.pending_session_activation
                .map(|pending| pending.session_id),
            id,
        );
        // Option trades the job title for the employee's model and effort,
        // the same reveal a task row's detail line performs. A group-local
        // Option engagement on the row's sidebar group counts the same.
        let alt_held = self.sidebar_alt_held || group_alt;
        let (detail, detail_provider) = if alt_held {
            self.boss_ui.queued_model_targets.get(&id).map_or_else(
                || {
                    (
                        session.map(|session| self.session_sidebar_model_detail(session)),
                        session.map(|session| session.provider),
                    )
                },
                |(key, provider, model, effort)| {
                    let name = self.model_display_name_on(*key, *provider, Some(model));
                    (
                        Some(match effort.as_deref() {
                            Some(effort) => format!(
                                "{name} · {}",
                                self.reasoning_effort_label_on(
                                    *key,
                                    *provider,
                                    Some(model),
                                    effort,
                                )
                            ),
                            None => name,
                        }),
                        Some(*provider),
                    )
                },
            )
        } else {
            (
                if self.boss_ui.workspace_transitions.contains(&id) {
                    Some(tr!("boss.status_switching_workspace"))
                } else {
                    self.boss_ui.job_titles.get(&id).cloned()
                },
                None,
            )
        };
        let (uses_worktree, activity_label) =
            employee_sidebar_details(session, unix_time(), alt_held);
        let project = session.and_then(|session| {
            self.state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)
        });
        let project_label = project.map_or_else(
            || tr!("sidebar.unknown_project"),
            |project| {
                if project.is_projectless() {
                    tr!("project.chat")
                } else {
                    project.display_name()
                }
            },
        );
        // Expired and queued rows lend their status slot to the archive
        // control on hover or keyboard focus. Queued work is cancelled;
        // employee history keeps the record.
        let archivable =
            self.boss_ui.expired.contains(&id) || self.boss_ui.queued.contains_key(&id);
        let group_name = SharedString::from(format!("boss-employee-row-{id}"));
        let archive_button = archivable.then(|| {
            let focus = self
                .sidebar_employee_archive_focuses
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone();
            self.sidebar_deliverable_button(
                &group_name,
                format!("boss-employee-archive-{id}"),
                &focus,
                "icons/archive.svg",
                tr!("session.archive"),
                cx,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.archive_pending_sidebar_employee(id, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.archive_pending_sidebar_employee(id, window, cx);
                    cx.stop_propagation();
                }
            }))
        });
        let status_slot = |indicator| {
            div()
                .flex_none()
                .w(px(20.0))
                .h(sp(TextRole::RowTitle.metrics().1))
                .flex()
                .items_center()
                .justify_center()
                .child(indicator)
        };
        let title_accessory = if status_indicator.is_some() || archive_button.is_some() {
            Some(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when_some(status_indicator, |row, indicator| {
                        // The status and archive control share a title-line
                        // slot, matching the task row's status placement.
                        if archivable {
                            row.child(
                                div()
                                    .flex_none()
                                    .overflow_hidden()
                                    .group_hover(group_name.clone(), |style| {
                                        style.w_0().opacity(0.0)
                                    })
                                    .child(status_slot(indicator)),
                            )
                        } else {
                            row.child(status_slot(indicator))
                        }
                    })
                    .when_some(archive_button, |row, button| row.child(button))
                    .into_any_element(),
            )
        } else {
            None
        };
        let row = div()
            .id(format!("boss-employee-{id}"))
            .debug_selector(|| format!("employee-row-{id}"))
            .when(archivable, |row| row.group(group_name.clone()))
            .tab_index(0)
            .h(px(NavigationRow::STANDARD.height(self.state.ui_font_size)))
            .w_full()
            .pl(px(sidebar::SIDEBAR_GROUP_CHILD_PADDING - 2.0))
            .pr(px(sidebar::SIDEBAR_ROW_PADDING))
            .flex()
            .items_center()
            .gap(px(NavigationRow::AVATAR_GAP))
            .rounded(px(9.0))
            .cursor_pointer()
            .sidebar_selection(&theme, selected, false)
            .on_activation(cx, move |this, _, cx| {
                this.request_session_activation(id, SessionActivationTransition::Visit, cx)
            })
            .on_drag(
                composer::SidebarSessionDrag {
                    session_id: id,
                    title: SharedString::from(identity.name.clone()),
                },
                |drag, _, _, cx| {
                    cx.new(|_| composer::SidebarDragChipView {
                        title: drag.title.clone(),
                        icon: crate::input::ATOM_SESSION_ICON,
                    })
                },
            )
            .child(self.boss_avatar_animated(identity, NavigationRow::AVATAR, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(NavigationRow::STANDARD.line_gap))
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .ui_text(TextRole::RowTitle)
                            .child(
                                div()
                                    .min_w_0()
                                    .when(!alt_held, |name| name.flex_1())
                                    .truncate()
                                    .text_color(theme.text)
                                    .child(identity.name.clone()),
                            )
                            .when(alt_held, |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .ui_text(TextRole::Detail)
                                        .text_color(theme.text_tertiary)
                                        .child(project_label),
                                )
                            })
                            .when_some(title_accessory, |row, accessory| row.child(accessory))
                            .when(attention_unread, |row| {
                                row.child(
                                    div()
                                        .id(format!("boss-employee-attention-{id}"))
                                        .flex_none()
                                        .size(px(12.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(Tooltip::text(tr!(
                                            "boss.employee_needs_attention"
                                        )))
                                        .child(div().size(px(7.0)).rounded_full().bg(theme.info)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_h(sp(15.0))
                            .ui_text(TextRole::Detail)
                            .text_color(theme.text_tertiary)
                            .when_some(detail_provider, |row, provider| {
                                row.child(crate::ui::provider_mark(
                                    provider,
                                    12.5,
                                    theme.text_tertiary,
                                ))
                            })
                            .when(!alt_held, |row| {
                                let title = detail.as_deref().unwrap_or_default();
                                row.when(!title.is_empty(), |row| {
                                    row.child(icon(
                                        self.boss_ui
                                            .employee_icons
                                            .get(&id)
                                            .copied()
                                            .flatten()
                                            .map(crate::custom_commands::icon_path)
                                            .unwrap_or_else(|| job_title_icon(title)),
                                        12.5,
                                        theme.text_tertiary,
                                    ))
                                })
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(detail.unwrap_or_default()),
                            )
                            .when(uses_worktree, |row| {
                                row.child(icon("icons/fork.svg", 11.0, theme.text_tertiary))
                            })
                            .when_some(activity_label, |row, label| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .ui_text(TextRole::Detail)
                                        .child(SharedString::from(label)),
                                )
                            }),
                    ),
            )
            .into_any_element();
        div()
            .w_full()
            .pb(px(sidebar::SIDEBAR_SESSION_ROW_GAP))
            .child(row)
            .into_any_element()
    }

    /// Cancel queued admission before dismissing the row. The daemon stop
    /// persists cancellation even when no session shell exists.
    fn archive_pending_sidebar_employee(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.boss_ui.queued.contains_key(&session_id) {
            if self.boss_ui.expired.contains(&session_id) {
                self.archive_sidebar_employee(session_id, cx);
            }
            return;
        }
        let key = self.boss_ui.states.iter().find_map(|(key, state)| {
            state
                .employees
                .iter()
                .any(|employee| employee.session_id == session_id)
                .then_some(*key)
        });
        let Some(client) =
            key.and_then(|key| self.daemons.supervisor(key).map(|daemon| daemon.client()))
        else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            return;
        };
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss {
                            operation: BossOperation::Control {
                                session_id,
                                action: waku_client::boss::EmployeeControl::Stop,
                            },
                        },
                    )
                })
                .await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(waku_client::ResponsePayload::Boss {
                            result: BossResult::Saved,
                        }) => {
                            this.archive_sidebar_employee(session_id, cx);
                            if let Some(session) = this.state.session_mut(session_id)
                                && !session.has_started()
                            {
                                // Unstarted shells cannot enter the ordinary task
                                // archive path. Persist their archive flag directly.
                                let now = unix_time();
                                session.archived_at = Some(now);
                                session.updated_at = now;
                                this.record_task_metadata(
                                    session_id,
                                    waku_protocol::task_metadata::TaskMetadataField::Archive,
                                );
                                this.save();
                            } else {
                                // A requeued session keeps the ordinary workspace
                                // safety checks and navigation when archived.
                                this.archive_session(session_id, window, cx);
                            }
                        }
                        Ok(_) => {}
                        Err(error) => this.show_toast(error.to_string()),
                    }
                });
            });
        })
        .detach();
    }

    /// An expired employee row's archive control: drops the row from the
    /// sidebar listing. The dismissal is sidebar-only and app-persisted —
    /// the daemon's roster is untouched, so the brain page's employee
    /// history still lists the record and reviving the employee resurfaces
    /// the row.
    pub(in crate::app) fn archive_sidebar_employee(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if !self.state.sidebar_archived_employees.insert(session_id) {
            return;
        }
        self.sidebar_rows_fingerprint.set(None);
        self.save();
        cx.notify();
    }

    /// A planning session's sidebar row — the boss section's session row
    /// without a persona: the plan's idea on the title line and a compass
    /// plus the localized kind label in the detail slot an employee spends
    /// on its job title.
    pub(in crate::app) fn render_boss_planning_row(
        &self,
        id: Uuid,
        shortcut_index: Option<usize>,
        reveal_on_activation: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let Some(session) = self.state.sessions.iter().find(|session| session.id == id) else {
            return div().into_any_element();
        };
        let Some(planning) = session.planning.as_ref() else {
            return div().into_any_element();
        };
        // The session's project carries the row's detail line, labeled the
        // way an ordinary task row names its project: the projectless
        // workspace reads "Chat", and a project missing from the catalog
        // owns up to being unknown rather than bluffing a name.
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id);
        let (planning_project_label, planning_project_icon) =
            if project.is_some_and(Project::is_projectless) {
                (tr!("project.chat"), "icons/chat.svg")
            } else {
                (
                    project
                        .map(Project::display_name)
                        .unwrap_or_else(|| tr!("sidebar.unknown_project")),
                    "icons/folder.svg",
                )
            };
        let status_indicator = self.session_status_indicator(session, &theme);
        let selected = sidebar::sidebar_session_selected(
            self.state.selected_session,
            self.pending_session_activation
                .map(|pending| pending.session_id),
            id,
        );
        let waku = cx.entity().downgrade();
        let menu = self.menu_handle(format!("boss-planning-{id}"), cx);
        let row_focus = menu.trigger_focus_handle().clone();
        let keyboard_menu = menu.clone();
        let group_name = SharedString::from(format!("boss-planning-row-{id}"));
        let archive_button = session_archivable(
            session,
            self.boss_ui
                .states
                .values()
                .any(|state| state.session_id == Some(session.id)),
        )
        .then(|| {
            let archive_focus = self
                .sidebar_session_archive_focuses
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone();
            div()
                .id(SharedString::from(format!("boss-planning-archive-{id}")))
                .track_focus(&archive_focus)
                .tab_index(0)
                .flex_none()
                .w_0()
                .h(sp(TextRole::RowTitle.metrics().1))
                .overflow_hidden()
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .opacity(0.0)
                .group_hover(group_name.clone(), |style| style.w(px(20.0)).opacity(1.0))
                .focus_visible(|style| style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.overlay))
                .tooltip(Tooltip::text_with_action(
                    tr!("session.archive"),
                    &ArchiveSession,
                ))
                .child(icon("icons/archive.svg", 12.0, theme.text_secondary))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.archive_session(id, window, cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.archive_session(id, window, cx);
                        cx.stop_propagation();
                    }
                }))
        });
        let row = div()
            .id(format!("boss-planning-{id}"))
            .group(group_name.clone())
            .track_focus(&row_focus)
            .tab_index(0)
            .h(px(NavigationRow::STANDARD.height(self.state.ui_font_size)))
            .w_full()
            .pl(px(sidebar::SIDEBAR_GROUP_CHILD_PADDING - 1.0))
            .pr(px(sidebar::SIDEBAR_ROW_PADDING))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(6.0))
            .cursor_pointer()
            .sidebar_selection(&theme, selected, false)
            .on_activation(cx, move |this, window, cx| {
                if reveal_on_activation {
                    this.reveal_sticky_sidebar_task(id, window, cx);
                } else {
                    this.request_session_activation(id, SessionActivationTransition::Visit, cx);
                }
            })
            .on_drag(
                composer::SidebarSessionDrag {
                    session_id: id,
                    title: SharedString::from(planning.idea.clone()),
                },
                |drag, _, _, cx| {
                    cx.new(|_| composer::SidebarDragChipView {
                        title: drag.title.clone(),
                        icon: crate::input::ATOM_PLANNING_ICON,
                    })
                },
            )
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key.as_str() == "f10" && event.keystroke.modifiers.shift {
                    keyboard_menu.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(26.))
                    .rounded_full()
                    .bg(theme.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        gpui::svg()
                            .path("icons/planning-mark.svg")
                            .w(px(10.))
                            .h(px(12.))
                            .text_color(theme.sidebar_drag_background),
                    ),
            )
            .child(
                boss_sidebar_label(
                    planning.idea.clone(),
                    planning_project_label,
                    None,
                    Some(planning_project_icon),
                    true,
                    &theme,
                    None,
                    None,
                    None,
                )
                .gap(px(NavigationRow::STANDARD.line_gap)),
            )
            .when_some(status_indicator, |row, indicator| {
                row.child(
                    div()
                        .flex_none()
                        .overflow_hidden()
                        .group_hover(group_name.clone(), |style| style.w_0().opacity(0.0))
                        .child(indicator),
                )
            })
            .when_some(archive_button, |row, button| row.child(button))
            .when_some(shortcut_index, |row, index| {
                row.child(
                    div()
                        .text_size(sp(11.0))
                        .text_color(theme.text_tertiary)
                        .child(sidebar::sidebar_shortcut_chip_label(index)),
                )
            });
        // The row's only menu gesture is the dismissal a task row's Archive
        // performs — an abandoned plan leaves the sidebar by the same flag
        // the post-finalization grace sweep sets.
        context_menu(
            div()
                .w_full()
                .pb(px(NavigationRow::STANDARD.after))
                .child(row),
            SharedString::from(format!("boss-planning-menu-{id}")),
            &menu,
            move |_cx| {
                let archive_waku = waku.clone();
                vec![
                    MenuItem::new(tr!("session.archive"), move |window, cx| {
                        let _ = archive_waku.update(cx, |waku, cx| {
                            waku.archive_session(id, window, cx);
                        });
                    })
                    .shortcut_action(&ArchiveSession)
                    .icon("icons/archive.svg"),
                ]
            },
        )
    }
}

/// The shared employee row geometry: a 42px row and a 24px avatar.
pub(in crate::app) const BOSS_EMPLOYEE_ROW_HEIGHT: f32 = 42.0;
pub(in crate::app) const BOSS_EMPLOYEE_AVATAR: f32 = 24.0;

/// The card's face — the same Gaze/still/placeholder `boss_avatar` and
/// `boss_avatar_animated` produce, painted from prepared rasters.
pub(in crate::app) fn boss_employee_avatar_element(
    avatar: &BossEmployeeAvatar,
    theme: &Theme,
) -> AnyElement {
    match avatar {
        BossEmployeeAvatar::Gaze { faces, shift } => {
            let faces = faces.clone();
            let shift = *shift;
            motion::pulse_elapsed(move |elapsed| {
                gaze_eye_frame(&faces, BOSS_EMPLOYEE_AVATAR, elapsed, shift)
            })
            .every(2)
            .into_any_element()
        }
        BossEmployeeAvatar::Still {
            image,
            circular,
            initial,
        } => {
            if let Some(image) = image {
                let image = gpui::img(image.clone()).size(px(BOSS_EMPLOYEE_AVATAR));
                return if *circular {
                    image.rounded_full().into_any_element()
                } else {
                    image.rounded(px(6.0)).into_any_element()
                };
            }
            let placeholder = div().size(px(BOSS_EMPLOYEE_AVATAR));
            let placeholder = if *circular {
                placeholder.rounded_full()
            } else {
                placeholder.rounded(px(6.0))
            };
            placeholder
                .bg(theme.overlay)
                .flex()
                .items_center()
                .justify_center()
                .child(initial.clone())
                .into_any_element()
        }
    }
}

/// The bound plan's chips — Open the plan's session while it resolves,
/// and Retry while its review is blocked.
#[track_caller]
pub(super) fn boss_employee_plan_chips(
    waku: &WeakEntity<Waku>,
    key: DaemonKey,
    session_id: Uuid,
    recovery: &BossEmployeePlanRecovery,
    slot: &str,
    theme: &Theme,
) -> AnyElement {
    let mut controls = div().flex().gap(px(4.0));
    if let Some(plan_session) = recovery.open {
        let open_waku = waku.clone();
        controls = controls.child(
            div()
                .id(SharedString::from(format!(
                    "required-plan-open-{slot}-{session_id}"
                )))
                .tab_index(0)
                .px(px(7.0))
                .h(px(22.0))
                .rounded(px(8.0))
                .bg(theme.overlay)
                .text_size(sp(12.0))
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .focus_visible(|s| s.bg(theme.focus_highlight()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_activation_app(move |_, cx| {
                    let _ = open_waku.update(cx, |this, cx| {
                        this.request_session_activation(
                            plan_session,
                            SessionActivationTransition::Visit,
                            cx,
                        )
                    });
                })
                .child(tr!("boss.plan_open_bound")),
        );
    }
    if recovery.retry {
        let retry_waku = waku.clone();
        controls = controls.child(
            div()
                .id(SharedString::from(format!(
                    "required-plan-retry-{slot}-{session_id}"
                )))
                .tab_index(0)
                .px(px(7.0))
                .h(px(22.0))
                .rounded(px(8.0))
                .bg(theme.overlay)
                .text_size(sp(12.0))
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .focus_visible(|s| s.bg(theme.focus_highlight()))
                .tooltip(Tooltip::text(tr!("boss.plan_retry_hint")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_activation_app(move |_, cx| {
                    let _ = retry_waku.update(cx, |this, cx| {
                        if this.boss_ui.pending {
                            this.show_toast(tr!("boss.loading"));
                            cx.notify();
                            return;
                        }
                        this.boss_request(
                            key,
                            BossOperation::RetryPlanReview { session_id },
                            BossReply::Resume,
                            cx,
                        )
                    });
                })
                .child(tr!("boss.plan_retry")),
        );
    }
    controls.into_any_element()
}

/// The Brain employee list keeps the same columns for every lifecycle.
/// Reasons, plan details, and recovery actions belong to other surfaces.
#[track_caller]
pub(in crate::app) fn boss_employee_row_element(
    row: &BossEmployeeRow,
    waku: &WeakEntity<Waku>,
    cx: &App,
) -> AnyElement {
    let theme = Theme::current(cx);
    let session_id = row.session_id;
    let (status_label, status_color) = row
        .status
        .clone()
        .unwrap_or_else(|| (tr!("boss.goals_status_unavailable"), theme.text_tertiary));
    let (status_icon, spin) = row.status_marker.unwrap_or(("icons/hourglass.svg", false));
    let marker = if spin {
        motion::spin_slow(icon(status_icon, 12.0, status_color))
    } else {
        icon(status_icon, 12.0, status_color).into_any_element()
    };
    div()
        .id(SharedString::from(format!(
            "boss-employee-row-{}-{session_id}",
            row.slot
        )))
        .when_some(row.focus.clone(), |element, focus| {
            element.track_focus(&focus)
        })
        .when(row.focus.is_none() && row.navigable, |element| {
            element.tab_index(0)
        })
        .h(px(BOSS_EMPLOYEE_ROW_HEIGHT))
        .w_full()
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .rounded(px(6.0))
        .when_some(row.aria.clone(), |element, aria| element.aria_label(aria))
        .when(row.navigable, |element| {
            let activate = waku.clone();
            element
                .cursor_pointer()
                .hover(|style| style.bg(theme.overlay))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .on_activation_app(move |_, cx| {
                    let _ = activate.update(cx, |this, cx| {
                        this.request_session_activation(
                            session_id,
                            SessionActivationTransition::Visit,
                            cx,
                        );
                    });
                })
        })
        .child(
            div()
                .flex_none()
                .size(px(BOSS_EMPLOYEE_AVATAR))
                .child(boss_employee_avatar_element(&row.avatar, &theme)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .ui_text(TextRole::RowTitle)
                .text_color(theme.text)
                .child(row.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .ui_text(TextRole::Detail)
                .text_color(theme.text_secondary)
                .child(
                    div()
                        .flex_none()
                        .child(icon(row.job_icon, 12.0, theme.text_tertiary)),
                )
                .child(div().min_w_0().truncate().child(row.detail.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .ui_text(TextRole::Detail)
                .text_color(theme.text_tertiary)
                .child(row.project.clone().unwrap_or_default()),
        )
        .child(
            div()
                .flex_none()
                .w(px(72.0))
                .text_right()
                .ui_text(TextRole::Detail)
                .text_color(theme.text_ghost)
                .children(
                    row.stamp
                        .map(|stamp| sidebar::format_time_ago(row.now.saturating_sub(stamp))),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "boss-employee-status-{}-{session_id}",
                    row.slot
                )))
                .flex_none()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(Tooltip::text(status_label))
                .child(marker),
        )
        .into_any_element()
}

/// A queued employee's wait reason for the sidebar row tooltip and the
/// Goals Pending row — the ticket's admission blocker when the scheduler
/// recorded one, else a neutral admission label. `rank` is the employee's
/// [`boss_queue_ranks`] position; non-queued employees return `None`.
pub(super) fn boss_queue_detail(
    employee: &waku_protocol::boss::BossEmployee,
    rank: Option<usize>,
) -> Option<String> {
    if employee.lifecycle() != waku_protocol::boss::EmployeeLifecycle::Queued {
        return None;
    }
    let detail = match employee.ticket.as_ref().and_then(|ticket| {
        ticket
            .blocked_by
            .iter()
            .find(|blocker| !matches!(blocker, waku_protocol::boss::AdmissionBlocker::Plan { .. }))
    }) {
        Some(waku_protocol::boss::AdmissionBlocker::ModelLimit { used, limit }) => tr!(
            "boss.goals_queue_model",
            model = employee
                .ticket
                .as_ref()
                .map(|ticket| ticket.model.as_str())
                .unwrap_or_default(),
            used = used,
            limit = limit
        ),
        Some(waku_protocol::boss::AdmissionBlocker::Plan { error }) => error.detail.clone(),
        Some(waku_protocol::boss::AdmissionBlocker::HostResources { detail })
        | Some(waku_protocol::boss::AdmissionBlocker::OutcomeWait { detail })
        | Some(waku_protocol::boss::AdmissionBlocker::EmployeeBase { detail }) => detail.clone(),
        None => {
            if employee.ticket.as_ref().is_some_and(|ticket| {
                ticket
                    .blocked_by
                    .iter()
                    .any(|b| matches!(b, waku_protocol::boss::AdmissionBlocker::Plan { .. }))
            }) {
                tr!("boss.plan_admission_not_evaluated")
            } else if rank == Some(1) {
                tr!("boss.goals_queue_admission")
            } else {
                tr!("boss.goals_queue_earlier")
            }
        }
    };
    Some(detail)
}

#[track_caller]
pub(in crate::app) fn boss_sidebar_label(
    name: String,
    job_title: String,
    revealed_project: Option<String>,
    job_icon: Option<&'static str>,
    show_job_icon: bool,
    theme: &Theme,
    provider: Option<ProviderKind>,
    title_accessory: Option<AnyElement>,
    trailing_detail: Option<AnyElement>,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .ui_text(TextRole::RowTitle)
                .child(
                    div()
                        .when(revealed_project.is_some(), |name| name.flex_none())
                        .when(revealed_project.is_none(), |name| {
                            name.min_w_0().flex_1().truncate()
                        })
                        .text_color(theme.text)
                        .child(name),
                )
                .when_some(revealed_project, |line, project| {
                    line.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .ui_text(TextRole::Detail)
                            .text_color(theme.text_tertiary)
                            .child(project),
                    )
                })
                .when_some(title_accessory, |line, accessory| line.child(accessory)),
        )
        .child(boss_sidebar_detail_line(
            div().child(job_title.clone()).into_any_element(),
            &job_title,
            job_icon,
            show_job_icon,
            theme,
            provider,
            trailing_detail,
        ))
}

pub(super) fn boss_sidebar_detail_line(
    job_title: AnyElement,
    title_for_icon: &str,
    job_icon: Option<&'static str>,
    show_job_icon: bool,
    theme: &Theme,
    provider: Option<ProviderKind>,
    trailing_detail: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .ui_text(TextRole::Detail)
        .text_color(theme.text_tertiary)
        .when_some(provider, |row, provider| {
            row.child(crate::ui::provider_mark(
                provider,
                12.0,
                theme.text_tertiary,
            ))
        })
        .when(
            show_job_icon && !title_for_icon.is_empty() && provider.is_none(),
            |row| {
                row.child(icon(
                    job_icon.unwrap_or_else(|| job_title_icon(title_for_icon)),
                    12.0,
                    theme.text_tertiary,
                ))
            },
        )
        .child(div().flex_1().min_w_0().truncate().child(job_title))
        .when_some(trailing_detail, |row, detail| row.child(detail))
}

pub(super) fn employee_sidebar_details(
    session: Option<&AgentSession>,
    now: u64,
    absolute_date: bool,
) -> (bool, Option<String>) {
    let Some(session) = session else {
        return (false, None);
    };
    (
        session.workspace.is_worktree(),
        sidebar::session_time_label(session, now, absolute_date),
    )
}

/// Fallback icon for job titles that match no category — an agent without
/// a robot motif.
const JOB_TITLE_FALLBACK_ICON: &str = "icons/brain.svg";

/// Last-resort employee icon categories, in precedence order: the first
/// category whose keyword list contains a complete title word wins, so
/// specialized work (bug fixing, localization, packaging, infrastructure,
/// database) is listed ahead of generic implementation. Keywords match
/// exact words only — no stemming or prefix matching.
const JOB_TITLE_ICON_CATEGORIES: &[(&[&str], &str)] = &[
    (&["bug", "fix", "bugfix", "debug"], "icons/bug.svg"),
    (
        &[
            "translate",
            "translation",
            "localize",
            "localization",
            "l10n",
            "i18n",
        ],
        "icons/languages.svg",
    ),
    (
        &[
            "dependency",
            "dependencies",
            "package",
            "packaging",
            "publish",
            "publishing",
        ],
        "icons/package.svg",
    ),
    (
        &[
            "infrastructure",
            "infra",
            "deploy",
            "deployment",
            "daemon",
            "server",
        ],
        "icons/server.svg",
    ),
    (
        &[
            "database",
            "databases",
            "sql",
            "query",
            "queries",
            "schema",
            "schemas",
        ],
        "icons/database.svg",
    ),
    (
        &["implement", "build", "migrate", "refactor"],
        "icons/terminal.svg",
    ),
    (&["investigate"], "icons/search.svg"),
    (&["verify", "validate", "smoke"], "icons/circle-check.svg"),
    (&["test", "qa"], "icons/beaker.svg"),
    (
        &["integrate", "merge", "land", "release"],
        "icons/git-merge.svg",
    ),
    (&["review", "audit"], "icons/eye.svg"),
    (&["design", "spec"], "icons/pencil.svg"),
    (&["research", "analyze"], "icons/folder-search.svg"),
    (&["write", "docs"], "icons/file-text.svg"),
    (&["security", "privacy"], "icons/lock.svg"),
    (&["measure", "benchmark", "perf"], "icons/gauge.svg"),
    (&["port", "migrate"], "icons/fork.svg"),
];

/// The icon a job title earns when no explicit icon was chosen: the first
/// category containing one of the title's complete words, or the brain
/// fallback. A word is a maximal run of Unicode letters or digits —
/// spaces, punctuation, hyphens, and underscores separate words — matched
/// case-insensitively against the category keywords.
pub(in crate::app) fn job_title_icon(title: &str) -> &'static str {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    JOB_TITLE_ICON_CATEGORIES
        .iter()
        .find(|(keywords, _)| {
            keywords
                .iter()
                .any(|keyword| words.iter().any(|word| word == keyword))
        })
        .map(|(_, icon)| *icon)
        .unwrap_or(JOB_TITLE_FALLBACK_ICON)
}

/// Every icon path the classifier can emit — the category table plus the
/// fallback — for the asset guard in `crate::assets`.
#[cfg(test)]
pub(crate) fn job_title_icon_paths() -> impl Iterator<Item = &'static str> {
    JOB_TITLE_ICON_CATEGORIES
        .iter()
        .map(|(_, icon)| *icon)
        .chain([JOB_TITLE_FALLBACK_ICON])
}

#[cfg(test)]
mod job_title_icon_tests {
    use super::{JOB_TITLE_FALLBACK_ICON, JOB_TITLE_ICON_CATEGORIES, job_title_icon};

    #[test]
    fn every_keyword_resolves_to_its_category() {
        let cases: &[(&str, &str)] = &[
            // Bug fixing precedes every other category.
            ("bug sweep", "icons/bug.svg"),
            ("hot fix", "icons/bug.svg"),
            ("bugfix release", "icons/bug.svg"),
            ("Debug Build Failure", "icons/bug.svg"),
            // Specialized categories beat generic implementation.
            ("Translate Strings", "icons/languages.svg"),
            ("Translation pass", "icons/languages.svg"),
            ("Localize the app", "icons/languages.svg"),
            ("Localization Crate Extraction", "icons/languages.svg"),
            ("l10n audit", "icons/languages.svg"),
            ("i18n support", "icons/languages.svg"),
            ("Dependency Build", "icons/package.svg"),
            ("untangle dependencies", "icons/package.svg"),
            ("package the release", "icons/package.svg"),
            ("packaging cleanup", "icons/package.svg"),
            ("Publish Docs Site", "icons/package.svg"),
            ("publishing pipeline", "icons/package.svg"),
            ("infrastructure refresh", "icons/server.svg"),
            ("infra work", "icons/server.svg"),
            ("Deploy Preview", "icons/server.svg"),
            ("deployment checklist", "icons/server.svg"),
            ("Daemon Refactor", "icons/server.svg"),
            ("server migration", "icons/server.svg"),
            ("Database work", "icons/database.svg"),
            ("sync databases", "icons/database.svg"),
            ("SQL Tuning", "icons/database.svg"),
            ("slow query", "icons/database.svg"),
            ("answer queries", "icons/database.svg"),
            ("Schema Migration", "icons/database.svg"),
            ("split schemas", "icons/database.svg"),
            ("Implement Feature", "icons/terminal.svg"),
            ("Build System", "icons/terminal.svg"),
            ("Migrate Store", "icons/terminal.svg"),
            ("Refactor Parser", "icons/terminal.svg"),
            ("Investigate Failure", "icons/search.svg"),
            ("Verify Steps", "icons/circle-check.svg"),
            ("Validate Results", "icons/circle-check.svg"),
            ("smoke check", "icons/circle-check.svg"),
            ("Test Runner", "icons/beaker.svg"),
            ("QA Pass", "icons/beaker.svg"),
            ("Integrate Branch", "icons/git-merge.svg"),
            ("Merge Queue", "icons/git-merge.svg"),
            ("Land Branch", "icons/git-merge.svg"),
            ("Release Train", "icons/git-merge.svg"),
            ("Review Diff", "icons/eye.svg"),
            ("Audit Logs", "icons/eye.svg"),
            ("Design Mockup", "icons/pencil.svg"),
            ("Spec Draft", "icons/pencil.svg"),
            ("Research Options", "icons/folder-search.svg"),
            ("Analyze Traces", "icons/folder-search.svg"),
            ("Write Docs", "icons/file-text.svg"),
            ("docs refresh", "icons/file-text.svg"),
            ("Security Hardening", "icons/lock.svg"),
            ("Privacy Pass", "icons/lock.svg"),
            ("Measure Startup", "icons/gauge.svg"),
            ("Benchmark Suite", "icons/gauge.svg"),
            ("perf work", "icons/gauge.svg"),
            ("Port Driver", "icons/fork.svg"),
        ];
        for (title, expected) in cases {
            assert_eq!(job_title_icon(title), *expected, "{title}");
        }
    }

    #[test]
    fn matches_only_complete_words() {
        let brain = JOB_TITLE_FALLBACK_ICON;
        for title in [
            "Local Cache Extraction", // "Local" is not "localize".
            "building",               // no stemming.
            "support",                // not "port".
            "performance",            // not "perf".
            "prefix",
            "Data Migration", // broad words stay unmatched.
            "migrate1234",    // a word runs through digits.
        ] {
            assert_eq!(job_title_icon(title), brain, "{title}");
        }
        // Punctuation, hyphens, and underscores separate words.
        assert_eq!(job_title_icon("smoke-test"), "icons/circle-check.svg");
        assert_eq!(job_title_icon("code_review"), "icons/eye.svg");
        assert_eq!(job_title_icon("qa-run"), "icons/beaker.svg");
        assert_eq!(job_title_icon("fix: regression"), "icons/bug.svg");
        assert_eq!(job_title_icon("write (docs)"), "icons/file-text.svg");
        assert_eq!(job_title_icon(""), brain);
        assert_eq!(job_title_icon("   "), brain);
        assert_eq!(job_title_icon("Uncategorized role"), brain);
    }

    #[test]
    fn category_order_breaks_ties() {
        // "Localization" (2) beats "Extraction"; specialized categories beat
        // implementation (6) regardless of title word order.
        assert_eq!(job_title_icon("Debug Build Failure"), "icons/bug.svg");
        assert_eq!(job_title_icon("Dependency Build"), "icons/package.svg");
        assert_eq!(job_title_icon("Localization Build"), "icons/languages.svg");
        assert_eq!(job_title_icon("Daemon Refactor"), "icons/server.svg");
        assert_eq!(job_title_icon("Schema Migration"), "icons/database.svg");
        // "migrate" belongs to implementation (6) and porting (17);
        // implementation wins, so only "port" reaches fork.
        assert_eq!(job_title_icon("Migrate Database"), "icons/database.svg");
        assert_eq!(job_title_icon("Port and Migrate"), "icons/terminal.svg");
    }

    #[test]
    fn every_category_icon_is_bundled() {
        for (_, icon) in JOB_TITLE_ICON_CATEGORIES {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join(icon);
            assert!(path.is_file(), "missing bundled icon {icon}");
        }
        let fallback = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(JOB_TITLE_FALLBACK_ICON);
        assert!(fallback.is_file(), "missing {JOB_TITLE_FALLBACK_ICON}");
    }
}
