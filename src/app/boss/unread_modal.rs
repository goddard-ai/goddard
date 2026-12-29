use super::*;
use crate::ui::menu::DismissMenu;
use waku_protocol::boss_chat::EventContent;

#[derive(Default)]
pub(super) struct UnreadModal {
    events: HashMap<DaemonKey, UnreadEvents>,
    open: Option<OpenModal>,
    dismissed: Option<(DaemonKey, Uuid)>,
}

struct UnreadEvents {
    newest_first: Vec<Uuid>,
    text: HashMap<Uuid, SharedString>,
}

struct OpenModal {
    key: DaemonKey,
    event: Uuid,
    focus: FocusHandle,
    next_focus: FocusHandle,
    dismiss_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
}

impl UnreadModal {
    pub(super) fn index(&mut self, key: DaemonKey, state: &BossState, seen: &HashSet<Uuid>) {
        let incoming = Waku::boss_incoming_events(state);
        let replied: HashSet<_> = state
            .chat_prompts
            .iter()
            .filter_map(|p| p.reply_to)
            .collect();
        let events: HashMap<_, _> = state
            .chat_events
            .iter()
            .map(|event| (event.id, event))
            .collect();
        let deliverables: HashMap<_, _> = state
            .deliverables
            .iter()
            .map(|item| (item.id, item))
            .collect();
        let mut unread: Vec<_> = state
            .chat_appearances
            .iter()
            .filter_map(|row| {
                let id = row.event_id;
                if row.repeated_context
                    || seen.contains(&id)
                    || replied.contains(&id)
                    || !incoming.contains(&id)
                {
                    return None;
                }
                let event = events.get(&id)?;
                let text = match &event.content {
                    EventContent::Deliverable { deliverable_id } => {
                        &deliverables.get(deliverable_id)?.name
                    }
                    _ => crate::app::transcript_view::boss_event_message_text(event)?,
                };
                Some((event.created_at, id, text))
            })
            .collect();
        unread.sort_by(|a, b| b.0.cmp(&a.0));
        self.events.insert(
            key,
            UnreadEvents {
                newest_first: unread.iter().map(|&(_, id, _)| id).collect(),
                text: unread
                    .into_iter()
                    .map(|(_, id, text)| (id, SharedString::from(text.to_owned())))
                    .collect(),
            },
        );
    }
}

impl Waku {
    pub(in crate::app) fn prune_boss_unread_modal(&mut self, key: DaemonKey, seen: &HashSet<Uuid>) {
        if let Some(events) = self.boss_ui.unread_modal.events.get_mut(&key) {
            for id in seen {
                events.text.remove(id);
            }
            events
                .newest_first
                .retain(|id| events.text.contains_key(id));
        }
    }

    pub(in crate::app) fn boss_unread_modal_is_open(&self) -> bool {
        self.boss_ui.unread_modal.open.is_some()
    }

    pub(in crate::app) fn set_boss_unread_modal(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.state.boss_unread_modal = enabled;
        let modal = &mut self.boss_ui.unread_modal;
        modal.events.clear();
        modal.dismissed = None;
        if enabled {
            for (&key, state) in &self.boss_ui.states {
                modal.index(key, state, &self.state.boss_chat_seen_events);
            }
        }
        self.save();
        cx.notify();
    }

    pub(in crate::app) fn close_boss_unread_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.boss_ui.unread_modal.open.take()
            && open.focus.contains_focused(window, cx)
        {
            let focus = open
                .previous_focus
                .filter(|focus| focus.is_rendered(window))
                .unwrap_or_else(|| self.composer_focus(cx));
            window.focus(&focus, cx);
        }
    }

    fn dismiss_boss_unread_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let modal = &mut self.boss_ui.unread_modal;
        if let Some(open) = &modal.open {
            modal.dismissed = modal
                .events
                .get(&open.key)
                .and_then(|events| events.newest_first.first().map(|&id| (open.key, id)));
        }
        self.close_boss_unread_modal(window, cx);
        cx.notify();
    }

    fn advance_boss_unread_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let modal = &mut self.boss_ui.unread_modal;
        let Some(open) = modal.open.as_mut() else {
            return;
        };
        self.state.boss_chat_seen_events.insert(open.event);
        self.state.boss_chat_received_results.remove(&open.event);
        self.boss_ui.chat_reading.indexed_state = None;
        let _ = self.store.defer_app_state(&self.state);
        if let Some(events) = modal.events.get_mut(&open.key) {
            events.text.remove(&open.event);
            events.newest_first.retain(|id| *id != open.event);
            if let Some(&id) = events.newest_first.first() {
                open.event = id;
                cx.notify();
                return;
            }
        }
        self.close_boss_unread_modal(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn render_boss_unread_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.state.boss_experiment_enabled
            || !self.state.boss_unread_modal
            || self.settings_page.is_some()
            || self.transcript_boss_chat_key().is_some()
        {
            self.close_boss_unread_modal(window, cx);
            return None;
        }
        let key = self
            .selected_surface_boss_key()
            .or_else(|| self.state.selected_session.map(|id| self.session_host(id)))
            .unwrap_or(DaemonKey::Local);
        let modal = &mut self.boss_ui.unread_modal;
        let Some(events) = modal
            .events
            .get(&key)
            .filter(|_| self.boss_ui.states.contains_key(&key))
        else {
            self.close_boss_unread_modal(window, cx);
            return None;
        };
        let Some(&latest) = events.newest_first.first() else {
            self.close_boss_unread_modal(window, cx);
            return None;
        };
        if modal.open.is_none()
            && (!window.is_window_active() || modal.dismissed == Some((key, latest)))
        {
            return None;
        }
        let open = modal.open.get_or_insert_with(|| {
            let previous_focus = window.focused(cx);
            let focus = cx.focus_handle();
            let next_focus = cx.focus_handle().tab_stop(true);
            let dismiss_focus = cx.focus_handle().tab_stop(true);
            window.focus(&next_focus, cx);
            OpenModal {
                key,
                event: latest,
                focus,
                next_focus,
                dismiss_focus,
                previous_focus,
            }
        });
        if open.key != key {
            self.close_boss_unread_modal(window, cx);
            cx.notify();
            return None;
        }
        if !events.text.contains_key(&open.event) {
            open.event = latest;
        }
        let current = open.event;
        let text = events.text.get(&current)?.clone();
        let more = events.newest_first.len() > 1;
        let theme = Theme::current(cx);
        let next = div()
            .id("boss-unread-next")
            .track_focus(&open.next_focus)
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.overlay)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(if more {
                tr!("boss.unread_modal_next")
            } else {
                tr!("boss.unread_modal_done")
            })
            .children(crate::app::modal_shortcut::hint(
                &GoToNextUnreadCompletion,
                "Workspace",
                &theme,
                window,
                cx,
            ))
            .on_activation(cx, Self::advance_boss_unread_modal);
        let dismiss = div()
            .id("boss-unread-dismiss")
            .track_focus(&open.dismiss_focus)
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .text_color(theme.text_secondary)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .child(tr!("boss.unread_modal_dismiss"))
            .on_activation(cx, Self::dismiss_boss_unread_modal);
        let next_focus = open.next_focus.clone();
        let dismiss_focus = open.dismiss_focus.clone();
        let card = div()
            .id("boss-unread-card")
            .key_context("BossUnreadModal")
            .track_focus(&open.focus)
            .tab_group()
            .tab_stop(false)
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "tab" {
                    let focus = if next_focus.is_focused(window) {
                        &dismiss_focus
                    } else {
                        &next_focus
                    };
                    window.focus(focus, cx);
                    cx.stop_propagation();
                }
            })
            .on_action(
                cx.listener(|this, _: &GoToNextUnreadCompletion, window, cx| {
                    cx.stop_propagation();
                    this.advance_boss_unread_modal(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &DismissMenu, window, cx| {
                cx.stop_propagation();
                this.dismiss_boss_unread_modal(window, cx);
            }))
            .w_full()
            .max_w(px(560.0))
            .max_h_full()
            .p(px(18.0))
            .rounded(px(16.0))
            .bg(theme.composer)
            .text_color(theme.text)
            .shadow_xl()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr!("boss.unread_modal_title")),
            )
            .child(div().id(current).min_h_0().overflow_y_scroll().child(text))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(dismiss)
                    .child(next),
            );
        let scrim = gpui::hsla(0.0, 0.0, 0.0, 0.34);
        let (scrim, card) = if cx.reduce_motion() {
            (
                div().absolute().inset_0().bg(scrim).into_any_element(),
                card.into_any_element(),
            )
        } else {
            (
                motion::scrim_enter("boss-unread-scrim", scrim).into_any_element(),
                motion::modal_enter("boss-unread-enter", card).into_any_element(),
            )
        };
        Some(
            gpui::deferred(
                div()
                    .id("boss-unread-layer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .p(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(scrim)
                    .child(card),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}
