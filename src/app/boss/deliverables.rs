//! Deliverable lists, row actions, and preview activation.

use super::*;
use crate::ui::style::{DesktopStyle, NavigationRow, TextRole};

pub(super) fn sidebar_deliverable_action_slot(group_name: SharedString) -> Div {
    div()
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
        .group_hover(group_name, |style| style.w(px(20.0)).opacity(1.0))
}

pub(super) fn sidebar_deliverable_unread_status_slot(
    group_name: SharedString,
    id: SharedString,
    indicator: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .group_hover(group_name, |style| style.invisible())
        .child(indicator)
}

impl BossUi {
    /// An unread deliverable opens at the top of its page — the offset a
    /// previous open left belongs to the version that was read, and a
    /// re-publish since then moves the content that position pointed at.
    /// A deliverable still read keeps its place across remounts.
    pub(super) fn forget_unread_deliverable_scroll(
        &mut self,
        key: DaemonKey,
        deliverable_id: Uuid,
    ) {
        let unread = self
            .states
            .get(&key)
            .and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == deliverable_id)
            })
            .is_some_and(|deliverable| {
                deliverable
                    .viewed_at
                    .is_none_or(|viewed| viewed < deliverable.updated_at)
            });
        if unread {
            self.deliverable_page_scroll.remove(&(key, deliverable_id));
        }
    }
}

/// The Deliverables library rows under `filter`. A planning session's
/// published plan document (`plan_id` set) stays inside its planning
/// flow — the Plans tab and the session row — so it never lists here
/// under any filter, just as the sidebar group skips it.
pub(super) fn boss_deliverable_rows(
    state: &BossState,
    filter: BossDeliverablesFilter,
) -> Vec<BossItem> {
    let mut deliverables: Vec<&waku_protocol::boss::BossDeliverable> = state
        .deliverables
        .iter()
        .filter(|deliverable| deliverable.plan_id.is_none())
        .filter(|deliverable| {
            let pinned = deliverable.pinned_at.is_some();
            let dormant = deliverable.dormant_at.is_some() && !pinned;
            let archived = deliverable.archived_at.is_some();
            match filter {
                BossDeliverablesFilter::All => !dormant && !archived,
                BossDeliverablesFilter::Pinned => pinned && !archived,
                BossDeliverablesFilter::Dormant => dormant && !archived,
                BossDeliverablesFilter::Archived => archived,
            }
        })
        .collect();
    // Pinned records lead the live list the way they lead the
    // sidebar group; every filter then sorts by last publish.
    deliverables.sort_by_key(|deliverable| {
        (
            !deliverable.pinned_at.is_some(),
            std::cmp::Reverse(deliverable.updated_at),
        )
    });
    deliverables
        .into_iter()
        .map(|deliverable| BossItem::Deliverable(deliverable.id))
        .collect()
}

impl Waku {
    /// A Recent deliverables row: the card chrome matches a task row, with the
    /// deliverable's display name on the title line and its file name in the
    /// detail slot a task would spend on its project. Everything the row
    /// needs was recorded at publish — no filesystem reads on the frame path.
    pub(in crate::app) fn render_sidebar_deliverable_row(
        &self,
        key: DaemonKey,
        deliverable_id: Uuid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(deliverable) = self.boss_ui.states.get(&key).and_then(|state| {
            state
                .deliverables
                .iter()
                .find(|deliverable| deliverable.id == deliverable_id)
        }) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let path = PathBuf::from(&deliverable.path);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&deliverable.path)
            .to_owned();
        let detail_icon = if deliverable.directory {
            "icons/folder.svg"
        } else {
            right_panel::file_icon_for_path(&deliverable.path)
        };
        // A remote daemon's path names its host's filesystem — the row keeps
        // the host in the detail line rather than pretending it is local.
        let file_name = match key {
            DaemonKey::Remote(host) => match self.remote_host_name(host) {
                Some(host) => format!("{file_name} · {host}"),
                None => file_name,
            },
            DaemonKey::Local => file_name,
        };
        let age = sidebar::format_time_ago(unix_time().saturating_sub(deliverable.updated_at));
        // Unread reads like a task's unseen completion: never opened, or
        // refreshed by a re-publish since the last open.
        let unread = deliverable
            .viewed_at
            .is_none_or(|viewed| viewed < deliverable.updated_at);
        let pinned = deliverable.pinned_at.is_some();
        let dormant = deliverable.dormant_at.is_some() && !pinned;
        let menu = self.menu_handle(format!("deliverable-{key:?}-{deliverable_id}"), cx);
        let keyboard_menu = menu.clone();
        let row_focus = menu.trigger_focus_handle().clone();
        // A clicked deliverable opens its task page — the boss chat that
        // published it — with the file armed as composer context; a
        // previewable local file also opens in the strip's file viewer
        // once the chat lands. The row keeps a selected highlight until a
        // send or session switch clears the arm.
        let armed = self.boss_ui.command_deliverable == Some((key, deliverable_id));
        let multi_selected = self
            .sidebar_multi_selection
            .contains(&sidebar::SidebarSelection::Deliverable(key, deliverable_id));
        let group_name = SharedString::from(format!("deliverable-row-{key:?}-{deliverable_id}"));
        // The row drags like a task row: the drop stages a deliverable
        // reference chip, so the payload carries the publishing daemon and
        // the plain file name the `@` row shows as its detail.
        let deliverable_drag = composer::SidebarDeliverableDrag {
            key,
            deliverable_id,
            name: SharedString::from(deliverable.name.clone()),
            detail: SharedString::from(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&deliverable.path)
                    .to_owned(),
            ),
        };
        // The mini controls share the task row's chrome: zero-width until
        // the row is hovered or the button takes keyboard focus. The
        // Finder button stays on non-Markdown files and directories; Markdown
        // opens in-app and keeps Reveal in the context menu. Remote paths
        // cannot be revealed locally.
        let markdown = !deliverable.directory
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
        let finder_button = (key == DaemonKey::Local && !markdown).then(|| {
            let focus = self
                .sidebar_deliverable_finder_focuses
                .borrow_mut()
                .entry((key, deliverable_id))
                .or_insert_with(|| cx.focus_handle())
                .clone();
            let finder_path = path.clone();
            let key_path = path.clone();
            self.sidebar_deliverable_button(
                &group_name,
                format!("deliverable-finder-{key:?}-{deliverable_id}"),
                &focus,
                "icons/folder-open.svg",
                tr!("common.reveal_in_finder"),
                cx,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                crate::platform::reveal_in_file_manager(&finder_path, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    crate::platform::reveal_in_file_manager(&key_path, cx);
                }
            })
        });
        let pin_focus = self
            .sidebar_deliverable_pin_focuses
            .borrow_mut()
            .entry((key, deliverable_id))
            .or_insert_with(|| cx.focus_handle())
            .clone();
        // Holding Option retasks the pin control the way a task row's
        // does: on a live row it sweeps to the dormant fold, on a dormant
        // row it restores.
        let pin_button = self
            .sidebar_deliverable_button(
                &group_name,
                format!("deliverable-pin-{key:?}-{deliverable_id}"),
                &pin_focus,
                if self.sidebar_alt_held {
                    if dormant {
                        "icons/rotate-cw.svg"
                    } else {
                        "icons/broom.svg"
                    }
                } else if pinned {
                    "icons/pin-filled.svg"
                } else {
                    "icons/pin.svg"
                },
                if self.sidebar_alt_held {
                    if dormant {
                        tr!("session.restore")
                    } else {
                        tr!("session.sweep")
                    }
                } else if pinned {
                    tr!("session.unpin")
                } else {
                    tr!("session.pin")
                },
                cx,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if event.modifiers().alt || this.sidebar_alt_held {
                    this.set_deliverable_dormant(key, deliverable_id, !dormant, cx);
                } else {
                    this.set_deliverable_pinned(key, deliverable_id, !pinned, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.set_deliverable_pinned(key, deliverable_id, !pinned, cx);
                    cx.stop_propagation();
                }
            }));
        let archive_focus = self
            .sidebar_deliverable_archive_focuses
            .borrow_mut()
            .entry((key, deliverable_id))
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let archive_button = self
            .sidebar_deliverable_button(
                &group_name,
                format!("deliverable-archive-{key:?}-{deliverable_id}"),
                &archive_focus,
                "icons/archive.svg",
                tr!("session.archive"),
                cx,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_deliverable_archived(key, deliverable_id, true, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.set_deliverable_archived(key, deliverable_id, true, cx);
                    cx.stop_propagation();
                }
            }));
        let row = div()
            .id(SharedString::from(format!(
                "deliverable-{key:?}-{deliverable_id}"
            )))
            .debug_selector(move || format!("deliverable-{key:?}-{deliverable_id}"))
            .group(group_name.clone())
            .w_full()
            .min_w_0()
            .pl(px(8.0))
            .pr(px(8.0))
            .h(px(NavigationRow::STANDARD.height(self.state.ui_font_size)))
            .py(px(NavigationRow::STANDARD.inset))
            .rounded(px(9.0))
            .cursor_default()
            .track_focus(&row_focus)
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            // The multi-selection wears an accent wash so it never reads as
            // the armed row's neutral highlight; hover and press deepen it
            // instead of dropping back to the single-selection tint.
            .when(multi_selected, |element| {
                element.bg(theme.accent.opacity(0.14))
            })
            .when(!multi_selected && armed, |element| {
                element.bg(theme.sidebar_item_background)
            })
            .hover(|element| {
                element.bg(if multi_selected {
                    theme.accent.opacity(0.2)
                } else {
                    theme.sidebar_item_background
                })
            })
            .active(|element| {
                element.bg(if multi_selected {
                    theme.accent.opacity(0.26)
                } else {
                    theme.sidebar_item_background
                })
            })
            .tooltip(Tooltip::text(
                deliverable
                    .source_path
                    .clone()
                    .unwrap_or_else(|| deliverable.path.clone()),
            ))
            // ⌘-click and ⌘⇧-click select like a task row; a plain click
            // opens the deliverable's task page.
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if modifiers.secondary(cx) {
                    // Selection owns the next keyboard action, even when a
                    // native preview held the keyboard before this click.
                    window.focus(&row_focus, cx);
                }
                if modifiers.secondary(cx) && modifiers.shift {
                    this.extend_sidebar_multi_selection(
                        sidebar::SidebarSelection::Deliverable(key, deliverable_id),
                        cx,
                    );
                } else if modifiers.secondary(cx) {
                    this.toggle_sidebar_multi_selection(
                        sidebar::SidebarSelection::Deliverable(key, deliverable_id),
                        cx,
                    );
                } else {
                    this.open_deliverable_task(key, deliverable_id, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key_name = event.keystroke.key.as_str();
                if matches!(key_name, "enter" | "space") {
                    this.open_deliverable_task(key, deliverable_id, cx);
                    cx.stop_propagation();
                } else if key_name == "f10" && event.keystroke.modifiers.shift {
                    keyboard_menu.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_drag(deliverable_drag, |drag, _, _, cx| {
                cx.new(|_| composer::SidebarDragChipView {
                    title: drag.name.clone(),
                    icon: crate::input::atom_ref_icon(
                        waku_protocol::model::AtomRefKind::Deliverable,
                    ),
                })
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(NavigationRow::STANDARD.line_gap))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .ui_text(TextRole::RowTitle)
                            .relative()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .ui_text(TextRole::RowTitle)
                                    .text_color(theme.text)
                                    .child(deliverable.name.clone()),
                            )
                            .children(finder_button)
                            .child(pin_button)
                            .child(archive_button)
                            // On hover the unread dot gives its right-edge
                            // slot to the quick actions, matching task rows.
                            .when(unread, |line| {
                                line.child(sidebar_deliverable_unread_status_slot(
                                    group_name.clone(),
                                    SharedString::from(format!(
                                        "deliverable-unread-{key:?}-{deliverable_id}"
                                    )),
                                    div().size(px(7.0)).rounded_full().bg(theme.info),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_h(sp(15.0))
                            .ui_text(TextRole::Detail)
                            .child(icon(detail_icon, 12.5, theme.text_tertiary))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .text_color(theme.text_tertiary)
                                    .child(div().min_w_0().truncate().child(file_name)),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_none()
                                    .ui_text(TextRole::Detail)
                                    .text_color(theme.text_tertiary)
                                    .child(age),
                            ),
                    ),
            );
        let waku = cx.entity().downgrade();
        context_menu(
            div()
                .w_full()
                .pb(px(sidebar::SIDEBAR_SESSION_ROW_GAP))
                .child(row),
            SharedString::from(format!("deliverable-menu-{key:?}-{deliverable_id}")),
            &menu,
            move |cx| {
                let pin_waku = waku.clone();
                let sweep_waku = waku.clone();
                let restore_waku = waku.clone();
                let archive_waku = waku.clone();
                let dismiss_waku = waku.clone();
                // The batch settles at open like a task row's menu: a menu on
                // a member of the multi-selection acts on the whole
                // deliverable batch, while a menu on an outsider drops the
                // set and acts on that row alone.
                let member = sidebar::SidebarSelection::Deliverable(key, deliverable_id);
                let (targets, all_pinned, dormant_targets) = waku
                    .update(cx, |waku, cx| {
                        let targets = if waku.sidebar_multi_selection.contains(&member) {
                            waku.sidebar_deliverable_multi_selection_targets()
                        } else {
                            waku.clear_sidebar_multi_selection(cx);
                            vec![(key, deliverable_id)]
                        };
                        let all_pinned = targets.iter().all(|(key, id)| {
                            waku.boss_deliverable(*key, *id)
                                .is_some_and(|deliverable| deliverable.pinned_at.is_some())
                        });
                        // A pinned record is never dormant — the same flag
                        // the row shows.
                        let dormant_targets = targets
                            .iter()
                            .copied()
                            .filter(|(key, id)| {
                                waku.boss_deliverable(*key, *id).is_some_and(|deliverable| {
                                    deliverable.dormant_at.is_some()
                                        && deliverable.pinned_at.is_none()
                                })
                            })
                            .collect::<Vec<_>>();
                        (targets, all_pinned, dormant_targets)
                    })
                    .unwrap_or((vec![(key, deliverable_id)], pinned, Vec::new()));
                let all_dormant = dormant_targets.len() == targets.len();
                // A batch labels every item with the count it acts on — the
                // multi-selection can hold members the row menu doesn't
                // show (folded rows), so the number is the honest contract.
                let batch = targets.len() > 1;
                let item_label = |single: &'static str, many: &'static str, count: usize| {
                    if batch {
                        tr!(many, count = count)
                    } else {
                        tr!(single).to_string()
                    }
                };
                let sweep_targets = targets
                    .iter()
                    .copied()
                    .filter(|target| !dormant_targets.contains(target))
                    .collect::<Vec<_>>();
                let pin_targets = targets.clone();
                let archive_targets = targets.clone();
                let restore_targets = dormant_targets;
                let dismiss_targets = targets;
                let mut items = vec![
                    MenuItem::new(tr!("deliverable.open"), {
                        let path = path.clone();
                        move |_, cx| crate::platform::open_with_default_app(&path, cx)
                    })
                    .icon("icons/external-link.svg"),
                    MenuItem::new(tr!("common.reveal_in_finder"), {
                        let path = path.clone();
                        move |_, cx| crate::platform::reveal_in_file_manager(&path, cx)
                    })
                    .icon("icons/folder-open.svg"),
                    MenuItem::Separator,
                    MenuItem::new(
                        if all_pinned {
                            item_label("session.unpin", "deliverable.unpin_many", pin_targets.len())
                        } else {
                            item_label("session.pin", "deliverable.pin_many", pin_targets.len())
                        },
                        move |_, cx| {
                            let _ = pin_waku.update(cx, |waku, cx| {
                                for (key, id) in pin_targets.iter().copied() {
                                    if waku.boss_deliverable(key, id).is_some_and(|deliverable| {
                                        deliverable.pinned_at.is_some() != !all_pinned
                                    }) {
                                        waku.set_deliverable_pinned(key, id, !all_pinned, cx);
                                    } else if waku.boss_deliverable(key, id).is_some() {
                                        waku.prune_deliverable_multi_selection(key, id);
                                    }
                                }
                            });
                        },
                    )
                    .shortcut_action(&ToggleSessionPin)
                    .icon(if all_pinned {
                        "icons/pin-off.svg"
                    } else {
                        "icons/pin.svg"
                    }),
                ];
                // Sweep and restore are complementary halves of the same
                // lifecycle, the same split a task row's menu makes: a
                // mixed batch can show both, each acting on the half it
                // applies to.
                if !all_dormant {
                    items.push(
                        MenuItem::new(
                            item_label(
                                "session.sweep",
                                "deliverable.sweep_many",
                                sweep_targets.len(),
                            ),
                            move |_, cx| {
                                let _ = sweep_waku.update(cx, |waku, cx| {
                                    for (key, id) in sweep_targets.iter().copied() {
                                        waku.set_deliverable_dormant(key, id, true, cx);
                                    }
                                });
                            },
                        )
                        .icon("icons/broom.svg"),
                    );
                }
                if !restore_targets.is_empty() {
                    items.push(
                        MenuItem::new(
                            item_label(
                                "session.restore",
                                "deliverable.restore_many",
                                restore_targets.len(),
                            ),
                            move |_, cx| {
                                let _ = restore_waku.update(cx, |waku, cx| {
                                    for (key, id) in restore_targets.iter().copied() {
                                        waku.set_deliverable_dormant(key, id, false, cx);
                                    }
                                });
                            },
                        )
                        .icon("icons/rotate-cw.svg"),
                    );
                }
                items.extend([
                    MenuItem::new(
                        item_label(
                            "session.archive",
                            "deliverable.archive_many",
                            archive_targets.len(),
                        ),
                        move |window, cx| {
                            let _ = archive_waku.update(cx, |waku, cx| {
                                let tasks = waku.sidebar_multi_selection_targets();
                                waku.archive_sidebar_targets(
                                    tasks,
                                    archive_targets.clone(),
                                    window,
                                    cx,
                                );
                            });
                        },
                    )
                    .shortcut_action(&ArchiveSession)
                    .icon("icons/archive.svg"),
                    MenuItem::Separator,
                    MenuItem::new(
                        item_label(
                            "deliverable.dismiss",
                            "deliverable.dismiss_many",
                            dismiss_targets.len(),
                        ),
                        move |_, cx| {
                            let _ = dismiss_waku.update(cx, |waku, cx| {
                                for (key, id) in dismiss_targets.iter().copied() {
                                    waku.dismiss_deliverable(key, id, cx);
                                }
                            });
                        },
                    )
                    .icon("icons/trash.svg"),
                ]);
                items
            },
        )
    }

    /// A deliverable row's hover-revealed mini control — the same zero-width
    /// chrome a task row's pin and archive buttons use: it expands under
    /// row hover or its own keyboard focus.
    pub(super) fn sidebar_deliverable_button(
        &self,
        group_name: &SharedString,
        id: String,
        focus: &FocusHandle,
        icon_path: &'static str,
        tooltip_text: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        sidebar_deliverable_action_slot(group_name.clone())
            .id(SharedString::from(id))
            .track_focus(focus)
            .tab_index(0)
            .focus_visible(|style| style.w(px(20.0)).opacity(1.0).bg(theme.focus_highlight()))
            .hover(|style| style.bg(theme.overlay))
            .active(|style| style.bg(theme.overlay_strong))
            .tooltip(Tooltip::text(tooltip_text))
            .child(icon(icon_path, 12.0, theme.text_secondary))
    }

    /// A previewable local file opens its task page with the file armed as
    /// composer context. Directories and files that cannot be previewed go
    /// to Finder without changing the current app surface.
    pub(in crate::app) fn open_deliverable_task(
        &mut self,
        key: DaemonKey,
        deliverable_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if !self.state.boss_experiment_enabled {
            return;
        }
        let path = self
            .boss_ui
            .states
            .get(&key)
            .and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == deliverable_id)
            })
            .map(|deliverable| (PathBuf::from(&deliverable.path), deliverable.directory));
        if key == DaemonKey::Local
            && let Some((path, recorded_directory)) = path
        {
            let exists = path.try_exists().unwrap_or(false);
            let directory = recorded_directory || path.is_dir();
            let action = deliverable_activation_action(&path, directory, exists && path.is_file());
            if action == DeliverableActivationAction::RevealInFileManager {
                self.mark_deliverable_viewed(key, deliverable_id, cx);
                crate::platform::reveal_in_file_manager(&path, cx);
                if !exists {
                    self.show_toast(tr!(
                        "files.unable_to_edit",
                        error = "the deliverable is unavailable"
                    ));
                    cx.notify();
                }
                return;
            }
        }
        let from = self.navigation_location();
        self.boss_ui
            .forget_unread_deliverable_scroll(key, deliverable_id);
        self.mark_deliverable_viewed(key, deliverable_id, cx);
        // Park before requesting Open: an in-flight Boss request can
        // activate a cached chat synchronously. Keep the outgoing page's
        // arm intact until activation records its history and files its draft.
        self.boss_ui.pending_deliverable = Some((key, deliverable_id, true, from));
        self.open_boss_chat(key, cx);
        self.sync_composer_placeholder(cx);
        cx.notify();
    }

    /// The parked preview page when it is the surface on screen — its armed
    /// deliverable's boss chat still selected. The render gate prunes stale
    /// state lazily; history reads this eagerly so a dead page never claims
    /// a back slot.
    pub(in crate::app) fn live_deliverable_page(&self) -> Option<(DaemonKey, Uuid)> {
        let page = self.boss_ui.deliverable_page?;
        (self.boss_ui.command_deliverable == Some(page)
            && self
                .boss_ui
                .states
                .get(&page.0)
                .is_some_and(|state| state.session_id == self.state.selected_session))
        .then_some(page)
    }

    /// Drop the deliverable preview page's hold on the composer's draft
    /// slot: file the visible text under the deliverable's own key, then
    /// hand the lane back to whatever draft the surface underneath owns.
    /// Returns whether a page was mounted — callers that conditionally
    /// re-point the composer skip the restore when nothing moved.
    pub(in crate::app) fn unmount_deliverable_page(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((_, deliverable_id)) = self.boss_ui.deliverable_page.take() else {
            return false;
        };
        // The page's pad keeps its transcript but loses its transient
        // chrome with the surface — a bubble or clear recovery bound to
        // the closed page must not greet the next mount.
        if let Some(scratchpad) = self.voice_scratchpads.get_mut(&deliverable_id) {
            scratchpad.press_to_talk_bubble = None;
            scratchpad.clear_undo = None;
        }
        if self
            .press_to_talk_bubble_edit
            .as_ref()
            .is_some_and(|edit| edit.owner == deliverable_id)
        {
            self.press_to_talk_bubble_edit = None;
        }
        let key = crate::persistence::ComposerDraftKey::Deliverable(deliverable_id);
        if !self.draft_key_incognito(key) {
            let draft = self.current_composer_draft(Some(key), cx);
            if self.composer_drafts.set(key, draft) {
                self.schedule_composer_draft_save(cx);
            }
        }
        self.restore_selected_composer_draft(cx);
        true
    }

    /// A history hop landing on a deliverable: the same landing
    /// `open_deliverable_task` produces — boss chat underneath, file armed,
    /// preview page mounted — but the stacks already moved, so the parked
    /// arm carries no visit flag and the chat's activation is `Silent`:
    /// recording either would re-enter the hop it restores.
    pub(in crate::app) fn show_deliverable_page(
        &mut self,
        key: DaemonKey,
        deliverable_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self
            .boss_ui
            .states
            .get(&key)
            .and_then(|state| state.session_id)
            .filter(|session_id| {
                self.state
                    .sessions
                    .iter()
                    .any(|session| session.id == *session_id)
            })
        else {
            return;
        };
        self.boss_ui
            .forget_unread_deliverable_scroll(key, deliverable_id);
        self.mark_deliverable_viewed(key, deliverable_id, cx);
        // Re-arming over a mounted page would orphan its draft slot — the
        // new arm stales `live_deliverable_page` while the composer still
        // holds the outgoing page's text.
        self.unmount_deliverable_page(cx);
        self.boss_ui.command_deliverable = Some((key, deliverable_id));
        self.boss_ui.pending_deliverable = Some((key, deliverable_id, false, None));
        self.sync_composer_placeholder(cx);
        self.request_session_activation(session_id, SessionActivationTransition::Silent, cx);
        cx.notify();
    }

    /// Opening a deliverable stamps it viewed on the owning daemon; the stamped
    /// state returns through the usual revision broadcast. The stamp is
    /// fire-and-forget outside `boss_request`'s pending gate — an in-flight
    /// list or save must never drop the view, and the view must never
    /// queue a click behind them.
    pub(in crate::app) fn mark_deliverable_viewed(
        &self,
        key: DaemonKey,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = client.request(
                    Uuid::nil(),
                    Uuid::nil(),
                    waku_client::Command::Boss {
                        operation: BossOperation::MarkDeliverableViewed { id },
                    },
                );
            })
            .detach();
    }
    /// The deferred half of a deliverable row click, fired when the activation
    /// it triggered lands. If the chat on screen is the deliverable's own
    /// boss, the armed composer context — which a session switch clears
    /// as belonging to the previous view — comes back, and a previewable
    /// local file takes the column as its own preview page.
    pub(in crate::app) fn complete_deliverable_activation(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some((key, deliverable_id, record_visit, from)) =
            self.boss_ui.pending_deliverable.take()
        else {
            return;
        };
        let Some((directory, path)) = self
            .boss_ui
            .states
            .get(&key)
            .filter(|state| state.session_id == Some(session_id))
            .and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == deliverable_id)
                    .map(|deliverable| (deliverable.directory, PathBuf::from(&deliverable.path)))
            })
        else {
            return;
        };
        self.boss_ui.command_deliverable = Some((key, deliverable_id));
        self.sync_composer_placeholder(cx);
        if directory || key != DaemonKey::Local {
            return;
        }
        if !right_panel::transfer_file_is_previewable(&path) {
            return;
        }
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        self.sync_right_panel_files_root(cx);
        if self.right_panel_files_root.as_deref() != Some(parent.as_path()) {
            return;
        }
        // A previewable file gets its own page — the file viewer fills the
        // boss chat's column rather than its right panel. The composer
        // keeps the armed deliverable's boss chip, so the page still reads as a
        // command to the boss with the file attached.
        self.capture_and_save_current_composer_draft(cx);
        self.boss_ui.deliverable_page = Some((key, deliverable_id));
        // The column's VoicePad owner just changed: a covered chat's pad
        // pauses and this deliverable's pad — if one exists — becomes the
        // surface's. Bubbles and holds bound to the covered composer die
        // with it.
        self.sync_voice_scratchpad_capture(cx);
        self.restore_selected_composer_draft(cx);
        if record_visit {
            // Opening the covered chat is preparation for the preview,
            // not an intermediate destination. Back returns to the surface
            // the user opened the deliverable from, including a planning chat.
            self.session_navigation
                .visit(from, NavigationLocation::Deliverable(key, deliverable_id));
        }
    }

    /// The daemon-owned record behind a sidebar deliverable row.
    pub(in crate::app) fn boss_deliverable(
        &self,
        key: DaemonKey,
        id: Uuid,
    ) -> Option<&waku_client::boss::BossDeliverable> {
        self.boss_ui
            .states
            .get(&key)
            .and_then(|state| state.deliverables.iter().find(|d| d.id == id))
    }

    /// A deliverable whose row left the sidebar — archived or dismissed —
    /// drops out of the multi-selection the way a departed task does.
    fn prune_deliverable_multi_selection(&mut self, key: DaemonKey, id: Uuid) {
        self.finish_sidebar_member(sidebar::SidebarSelection::Deliverable(key, id));
    }

    /// Task affordances on a deliverable row are daemon mutations — the deliverable
    /// record is boss state, so the pin, sweep, and archive the row shows
    /// round-trip through the owning daemon like a publish or dismiss.
    pub(in crate::app) fn set_deliverable_pinned(
        &mut self,
        key: DaemonKey,
        id: Uuid,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.prune_deliverable_multi_selection(key, id);
        self.record_deliverable_intent(
            key,
            waku_protocol::sidebar_intent::SidebarEdit::DeliverablePin { id, pinned },
            cx,
        );
    }

    fn set_deliverable_dormant(
        &mut self,
        key: DaemonKey,
        id: Uuid,
        dormant: bool,
        cx: &mut Context<Self>,
    ) {
        self.prune_deliverable_multi_selection(key, id);
        self.record_deliverable_intent(
            key,
            waku_protocol::sidebar_intent::SidebarEdit::DeliverableDormant { id, dormant },
            cx,
        );
    }

    pub(in crate::app) fn set_deliverable_archived(
        &mut self,
        key: DaemonKey,
        id: Uuid,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        if archived {
            self.prune_deliverable_multi_selection(key, id);
        }
        self.record_deliverable_intent(
            key,
            waku_protocol::sidebar_intent::SidebarEdit::DeliverableArchive { id, archived },
            cx,
        );
    }

    /// Dismiss removes the record outright — the same prune an archive
    /// applies, then the daemon call that deletes it.
    fn dismiss_deliverable(&mut self, key: DaemonKey, id: Uuid, cx: &mut Context<Self>) {
        self.prune_deliverable_multi_selection(key, id);
        self.boss_request(
            key,
            BossOperation::DismissDeliverable { id },
            BossReply::List,
            cx,
        );
    }
    /// The deliverable library — every published record, not just the
    /// sidebar's 12-hour recents, behind All/Pinned/Dormant/Archived.
    pub(super) fn render_boss_deliverables_section(
        &mut self,
        key: DaemonKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let filter = self
            .boss_ui
            .deliverables_filter
            .get(&key)
            .copied()
            .unwrap_or_default();
        let segmented = self.boss_segmented(
            "boss-deliverables-filter",
            vec![
                (BossDeliverablesFilter::All, tr!("boss.deliverables_all")),
                (
                    BossDeliverablesFilter::Pinned,
                    tr!("boss.deliverables_pinned"),
                ),
                (
                    BossDeliverablesFilter::Dormant,
                    tr!("boss.deliverables_dormant"),
                ),
                (
                    BossDeliverablesFilter::Archived,
                    tr!("boss.deliverables_archived"),
                ),
            ],
            filter,
            cx,
            move |this, picked, _, cx| {
                this.boss_ui.deliverables_filter.insert(key, picked);
                this.sync_boss_page_rows();
                cx.notify();
            },
        );
        let body: AnyElement = if self.boss_ui.rows.is_empty() {
            let title = match filter {
                BossDeliverablesFilter::All => tr!("boss.deliverables_empty_all"),
                BossDeliverablesFilter::Pinned => tr!("boss.deliverables_empty_pinned"),
                BossDeliverablesFilter::Dormant => tr!("boss.deliverables_empty_dormant"),
                BossDeliverablesFilter::Archived => tr!("boss.deliverables_empty_archived"),
            };
            boss_empty_state(
                &theme,
                "icons/file-text.svg",
                title,
                tr!("boss.deliverables_empty_hint"),
            )
            .into_any_element()
        } else {
            self.boss_item_list(cx).into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.separator)
                    .child(segmented)
                    .child(div().flex_1()),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(CONTENT_MAX_WIDTH + 48.0))
                    .mx_auto()
                    .px(px(16.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .into_any_element()
    }

    // ── Chains ───────────────────────────────────────────────────────────
    /// A library deliverable row — the sidebar row's name/type/age/unread
    /// cues at task-row density, opening the same preview page on click.
    /// Remote records keep their host in the detail line and offer no
    /// local Finder actions.
    pub(super) fn render_boss_deliverable_row(
        &self,
        key: DaemonKey,
        deliverable_id: Uuid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(deliverable) = self
            .boss_ui
            .states
            .get(&key)
            .and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == deliverable_id)
            })
            .cloned()
        else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let path = PathBuf::from(&deliverable.path);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&deliverable.path)
            .to_owned();
        let detail_icon = if deliverable.directory {
            "icons/folder.svg"
        } else {
            right_panel::file_icon_for_path(&deliverable.path)
        };
        let file_name = match key {
            DaemonKey::Remote(host) => match self.remote_host_name(host) {
                Some(host) => format!("{file_name} · {host}"),
                None => file_name,
            },
            DaemonKey::Local => file_name,
        };
        let age = sidebar::format_time_ago(unix_time().saturating_sub(deliverable.updated_at));
        let unread = deliverable
            .viewed_at
            .is_none_or(|viewed| viewed < deliverable.updated_at);
        let pinned = deliverable.pinned_at.is_some();
        let dormant = deliverable.dormant_at.is_some() && !pinned;
        let archived = deliverable.archived_at.is_some();
        let local = key == DaemonKey::Local;
        let menu = self.menu_handle(format!("boss-deliverable-{key:?}-{deliverable_id}"), cx);
        let keyboard_menu = menu.clone();
        let row_focus = menu.trigger_focus_handle().clone();
        let waku = cx.entity().downgrade();
        let row = div()
            .id(SharedString::from(format!(
                "boss-deliverable-row-{key:?}-{deliverable_id}"
            )))
            .track_focus(&row_focus)
            .tab_index(0)
            .h(px(42.0))
            .w_full()
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.overlay))
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(
                deliverable
                    .source_path
                    .clone()
                    .unwrap_or_else(|| deliverable.path.clone()),
            ))
            .on_activation(cx, move |this, _, cx| {
                this.open_deliverable_task(key, deliverable_id, cx)
            })
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key.as_str() == "f10" && event.keystroke.modifiers.shift {
                    keyboard_menu.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(icon(detail_icon, 15.0, theme.text_secondary))
            .child(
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
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(sp(14.0))
                                    .line_height(sp(17.0))
                                    .text_color(theme.text)
                                    .child(deliverable.name.clone()),
                            )
                            .when(unread, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .bg(theme.info),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w_0()
                            .text_size(sp(12.5))
                            .line_height(sp(15.0))
                            .text_color(theme.text_tertiary)
                            .child(div().min_w_0().truncate().child(file_name))
                            .when(dormant, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme.text_ghost)
                                        .child(tr!("boss.deliverable_dormant")),
                                )
                            })
                            .when(archived, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme.text_ghost)
                                        .child(tr!("boss.deliverable_archived_tag")),
                                )
                            }),
                    ),
            )
            .when(pinned, |row| {
                row.child(icon("icons/pin-filled.svg", 12.0, theme.text_tertiary))
            })
            .child(
                div()
                    .flex_none()
                    .w(px(72.0))
                    .text_right()
                    .text_size(sp(12.0))
                    .text_color(theme.text_ghost)
                    .child(age),
            );
        context_menu(
            div().w_full().child(row),
            SharedString::from(format!("boss-deliverable-menu-{key:?}-{deliverable_id}")),
            &menu,
            move |_cx| {
                let mut items = Vec::new();
                if local {
                    items.push(
                        MenuItem::new(tr!("deliverable.open"), {
                            let path = path.clone();
                            move |_, cx| crate::platform::open_with_default_app(&path, cx)
                        })
                        .icon("icons/external-link.svg"),
                    );
                    items.push(
                        MenuItem::new(tr!("common.reveal_in_finder"), {
                            let path = path.clone();
                            move |_, cx| crate::platform::reveal_in_file_manager(&path, cx)
                        })
                        .icon("icons/folder-open.svg"),
                    );
                    items.push(MenuItem::Separator);
                }
                {
                    let waku = waku.clone();
                    items.push(
                        MenuItem::new(
                            if pinned {
                                tr!("session.unpin")
                            } else {
                                tr!("session.pin")
                            },
                            move |_, cx| {
                                let _ = waku.update(cx, |waku, cx| {
                                    waku.set_deliverable_pinned(key, deliverable_id, !pinned, cx);
                                });
                            },
                        )
                        .icon(if pinned {
                            "icons/pin-off.svg"
                        } else {
                            "icons/pin.svg"
                        }),
                    );
                }
                {
                    let waku = waku.clone();
                    items.push(
                        MenuItem::new(
                            if dormant {
                                tr!("session.restore")
                            } else {
                                tr!("session.sweep")
                            },
                            move |_, cx| {
                                let _ = waku.update(cx, |waku, cx| {
                                    waku.set_deliverable_dormant(key, deliverable_id, !dormant, cx);
                                });
                            },
                        )
                        .icon(if dormant {
                            "icons/rotate-cw.svg"
                        } else {
                            "icons/broom.svg"
                        }),
                    );
                }
                {
                    let waku = waku.clone();
                    items.push(
                        MenuItem::new(
                            if archived {
                                tr!("common.unarchive")
                            } else {
                                tr!("session.archive")
                            },
                            move |_, cx| {
                                let _ = waku.update(cx, |waku, cx| {
                                    waku.set_deliverable_archived(
                                        key,
                                        deliverable_id,
                                        !archived,
                                        cx,
                                    );
                                });
                            },
                        )
                        .icon("icons/archive.svg"),
                    );
                }
                items.push(MenuItem::Separator);
                let dismiss_waku = waku.clone();
                items.push(
                    MenuItem::new(tr!("deliverable.dismiss"), move |_, cx| {
                        let _ = dismiss_waku.update(cx, |waku, cx| {
                            waku.dismiss_deliverable(key, deliverable_id, cx);
                        });
                    })
                    .icon("icons/trash.svg"),
                );
                items
            },
        )
        .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app) enum DeliverableActivationAction {
    Preview,
    RevealInFileManager,
}

pub(in crate::app) fn deliverable_activation_action(
    path: &Path,
    directory: bool,
    is_file: bool,
) -> DeliverableActivationAction {
    if directory || !is_file || !right_panel::transfer_file_is_previewable(path) {
        DeliverableActivationAction::RevealInFileManager
    } else {
        DeliverableActivationAction::Preview
    }
}
