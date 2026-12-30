use std::time::{Duration, Instant};

use super::*;
use crate::ui::ActivationExt;
use crate::ui::style::{DesktopStyle, NavigationRow, SidebarRowStyle, TextRole};
use waku_client::{Command, DaemonKey, ResponsePayload};
use waku_protocol::boss::{BossOperation, BossResult, BossTaskHandoff};

const REFRESH_AFTER: Duration = Duration::from_secs(45);

pub(super) struct TaskHandoffView {
    pub(super) selected: bool,
    pub(super) reveal: Option<Uuid>,
    pub(super) mode_focus: Option<[FocusHandle; 2]>,
    pub(super) row_focus: HashMap<Uuid, FocusHandle>,
    loading: bool,
    failed: bool,
    checked_at: Option<Instant>,
    rows: Arc<Vec<BossTaskHandoff>>,
    counts: HashMap<Uuid, usize>,
    total: usize,
    list: ListState,
    scrollbar: Rc<ScrollbarState>,
    projection: Option<HandoffProjection>,
}

impl Default for TaskHandoffView {
    fn default() -> Self {
        Self {
            selected: false,
            reveal: None,
            mode_focus: None,
            row_focus: HashMap::new(),
            loading: false,
            failed: false,
            checked_at: None,
            rows: Arc::default(),
            counts: HashMap::new(),
            total: 0,
            list: ListState::new(0, ListAlignment::Top, px(480.0)),
            scrollbar: ScrollbarState::new(),
            projection: None,
        }
    }
}

struct HandoffProjection {
    rows: Arc<Vec<BossTaskHandoff>>,
    project: Option<Uuid>,
    query: String,
    unverified_at: Option<usize>,
    indices: Arc<Vec<usize>>,
    focus: Arc<Vec<FocusHandle>>,
}

impl Waku {
    pub(super) fn schedule_task_handoff_refresh(
        &self,
        key: DaemonKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.boss_ui.states.contains_key(&key)
            || self.boss_ui.task_handoffs.get(&key).is_some_and(|view| {
                view.loading
                    || view
                        .checked_at
                        .is_some_and(|at| at.elapsed() < REFRESH_AFTER)
            })
        {
            return;
        }
        cx.on_next_frame(window, move |this, _, cx| {
            this.refresh_task_handoffs(key, cx)
        });
    }

    fn refresh_task_handoffs(&mut self, key: DaemonKey, cx: &mut Context<Self>) {
        let view = self.boss_ui.task_handoffs.entry(key).or_default();
        if view.loading
            || view
                .checked_at
                .is_some_and(|at| at.elapsed() < REFRESH_AFTER)
        {
            return;
        }
        let client = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client());
        view.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = if let Some(client) = client {
                cx.background_executor()
                    .spawn(async move {
                        client.request(
                            Uuid::nil(),
                            Uuid::nil(),
                            Command::Boss {
                                operation: BossOperation::TaskHandoffs,
                            },
                        )
                    })
                    .await
                    .ok()
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                let view = this.boss_ui.task_handoffs.entry(key).or_default();
                view.loading = false;
                view.checked_at = Some(Instant::now());
                if let Some(ResponsePayload::Boss {
                    result: BossResult::TaskHandoffs { rows },
                }) = result
                {
                    if view.rows.as_ref() != &rows {
                        view.counts.clear();
                        view.total = 0;
                        for row in rows.iter().filter(|row| !row.workspace_unavailable) {
                            *view.counts.entry(row.project_id).or_default() += 1;
                            view.total += 1;
                        }
                        view.rows = Arc::new(rows);
                    }
                    view.failed = false;
                } else {
                    view.failed = true;
                }
                cx.notify();
            });
            cx.background_executor().timer(REFRESH_AFTER).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn render_task_handoff_toggle(
        &mut self,
        key: DaemonKey,
        project: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = self.boss_ui.task_handoffs.entry(key).or_default();
        let selected = view.selected;
        // Keep the recovery filter reachable for unverified work and failed checks.
        if !selected && view.checked_at.is_some() && !view.failed && view.rows.is_empty() {
            return div();
        }
        let count = (view.checked_at.is_some() && !view.failed)
            .then(|| project.map_or(view.total, |id| view.counts.get(&id).copied().unwrap_or(0)));
        let focus = view.mode_focus.get_or_insert_with(|| {
            [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ]
        });
        let theme = Theme::current(cx);
        let weak = cx.entity().downgrade();
        let toggle = |handoffs: bool, label: SharedString| {
            let active = selected == handoffs;
            let weak = weak.clone();
            div()
                .id(if handoffs {
                    "boss-tasks-needs-handoff"
                } else {
                    "boss-tasks-all"
                })
                .debug_selector(move || {
                    if handoffs {
                        "boss-tasks-needs-handoff".to_owned()
                    } else {
                        "boss-tasks-all".to_owned()
                    }
                })
                .aria_label(label.clone())
                .track_focus(&focus[usize::from(handoffs)])
                .cursor_pointer()
                .px(px(8.0))
                .py(px(5.0))
                .border_b(px(2.0))
                .border_color(if active {
                    theme.accent
                } else {
                    theme.separator
                })
                .ui_text(TextRole::Compact)
                .when(active, |el| el.font_weight(FontWeight::SEMIBOLD))
                .text_color(if active {
                    theme.text
                } else {
                    theme.text_secondary
                })
                .hover(|style| style.bg(theme.overlay))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .on_activation_app(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.boss_ui.task_handoffs.entry(key).or_default().selected = handoffs;
                        if handoffs {
                            this.refresh_task_handoffs(key, cx);
                        }
                        cx.notify();
                    });
                })
                .child(label)
        };
        div()
            .flex_none()
            .flex()
            .gap(px(8.0))
            .mb(px(6.0))
            .child(toggle(false, tr!("boss.handoff_all_tasks").into()))
            .child(toggle(
                true,
                match count {
                    Some(count) => tr!("boss.handoff_filter_count", count = count).into(),
                    None => tr!("boss.handoff_filter").into(),
                },
            ))
    }

    pub(super) fn render_task_handoff_list(
        &mut self,
        key: DaemonKey,
        project: Option<Uuid>,
        cx: &mut Context<Self>,
    ) -> Div {
        let weak = cx.entity().downgrade();
        let theme = Theme::current(cx);
        let query = &self.boss_ui.goals_query;
        let view = self.boss_ui.task_handoffs.entry(key).or_default();
        let projection_stale = view.projection.as_ref().is_none_or(|projection| {
            !Arc::ptr_eq(&projection.rows, &view.rows)
                || projection.project != project
                || projection.query != *query
        });
        if projection_stale {
            let indices: Vec<_> = view
                .rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    (project.is_none_or(|project| project == row.project_id)
                        && (query.is_empty()
                            || row.job_title.to_lowercase().contains(query)
                            || row
                                .outcome
                                .as_ref()
                                .is_some_and(|title| title.to_lowercase().contains(query))))
                    .then_some(index)
                })
                .collect();
            let unverified_at = indices
                .iter()
                .position(|index| view.rows[*index].workspace_unavailable);
            let keep_scroll = view
                .projection
                .as_ref()
                .is_some_and(|previous| previous.project == project && previous.query == *query);
            let scroll = view.list.logical_scroll_top();
            let mut previous_focus = std::mem::take(&mut view.row_focus);
            let focus: Vec<_> = indices
                .iter()
                .map(|index| {
                    let id = view.rows[*index].session_id;
                    let handle = previous_focus
                        .remove(&id)
                        .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                    view.row_focus.insert(id, handle.clone());
                    handle
                })
                .collect();
            let mut list_focus: Vec<_> = focus.iter().cloned().map(Some).collect();
            if let Some(index) = unverified_at {
                list_focus.insert(index, None);
            }
            let item_count = list_focus.len();
            view.list.reset(item_count);
            view.list.splice_focusable(0..item_count, list_focus);
            if keep_scroll {
                view.list.scroll_to(scroll);
            }
            view.projection = Some(HandoffProjection {
                rows: view.rows.clone(),
                project,
                query: query.clone(),
                unverified_at,
                indices: Arc::new(indices),
                focus: Arc::new(focus),
            });
        }
        let projection = view.projection.as_ref().unwrap();
        if let Some(employee) = view.reveal
            && let Some(index) = projection
                .indices
                .iter()
                .position(|&index| view.rows[index].session_id == employee)
        {
            view.list.scroll_to_reveal_item(
                index + usize::from(projection.unverified_at.is_some_and(|at| at <= index)),
            );
            view.reveal = None;
        }
        let message = if view.failed {
            Some(tr!("boss.handoff_unavailable"))
        } else if view.checked_at.is_none() {
            Some(tr!("boss.handoff_loading"))
        } else if projection.indices.is_empty() {
            Some(if project.is_some() || !query.is_empty() {
                tr!("boss.handoff_no_matches")
            } else {
                tr!("boss.handoff_empty")
            })
        } else {
            None
        };
        let mut panel = div().flex_1().min_h_0().flex().flex_col();
        if let Some(message) = message {
            panel = panel.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .ui_text(TextRole::Detail)
                    .text_color(theme.text_secondary)
                    .child(message),
            );
        }
        let rows = projection.rows.clone();
        let indices = projection.indices.clone();
        let focuses = projection.focus.clone();
        let unverified_at = projection.unverified_at;
        let state = view.list.clone();
        let scrollbar = view.scrollbar.clone();
        let now = unix_time();
        let height = NavigationRow::STANDARD.height(self.state.ui_font_size);
        panel.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    list(state.clone(), move |index, _, cx| {
                        let theme = Theme::current(cx);
                        if unverified_at == Some(index) {
                            return div()
                                .px(px(8.0))
                                .py(px(5.0))
                                .bg(theme.inset)
                                .ui_text(TextRole::Detail)
                                .text_color(theme.text_secondary)
                                .child(tr!("boss.handoff_unverified"))
                                .into_any_element();
                        }
                        let offset =
                            usize::from(unverified_at.is_some_and(|position| index > position));
                        let row = &rows[indices[index - offset]];
                        render_handoff_row(
                            row,
                            key,
                            now,
                            &weak,
                            &theme,
                            &focuses[index - offset],
                            height,
                        )
                        .into_any_element()
                    })
                    .size_full(),
                )
                .child(scrollbar::vertical(&state, &scrollbar)),
        )
    }
}

fn render_handoff_row(
    row: &BossTaskHandoff,
    key: DaemonKey,
    now: u64,
    waku: &WeakEntity<Waku>,
    theme: &Theme,
    focus_handle: &FocusHandle,
    height: f32,
) -> Div {
    let waku = waku.clone();
    let session = row.session_id;
    let project_icon = if key.is_remote() {
        "icons/globe.svg"
    } else {
        "icons/folder.svg"
    };
    let outcome = row
        .outcome
        .as_ref()
        .filter(|title| title.as_str() != row.job_title.as_str());
    let time =
        (row.stopped_at != 0).then(|| sidebar::format_time_ago(now.saturating_sub(row.stopped_at)));
    let button = sidebar::task_row_frame(
        SharedString::from(format!("boss-handoff-{session}")),
        px(height),
    )
    .debug_selector(move || format!("boss-handoff-{session}"))
    .track_focus(focus_handle)
    .sidebar_selection(theme, false, false)
    .flex()
    .flex_col()
    .gap(px(NavigationRow::STANDARD.line_gap))
    .on_activation_app(move |_, cx| {
        let _ = waku.update(cx, |this, cx| {
            // Some recoverable worktrees predate requests. Keep their employee
            // transcript reachable if there is no coordinator for the handoff.
            let coordinator = this
                .boss_ui
                .states
                .get(&key)
                .and_then(|state| {
                    state
                        .chat_requests
                        .iter()
                        .find(|r| r.employees.contains(&session))
                })
                .and_then(|r| r.coordinator_session)
                .filter(|id| {
                    this.state
                        .sessions
                        .iter()
                        .any(|s| s.id == *id && !s.is_side_chat())
                });
            if let Some(id) = coordinator {
                this.select_session(id, cx);
            } else {
                this.request_session_activation(session, SessionActivationTransition::Visit, cx);
            }
        });
    })
    .child(
        div()
            .flex()
            .child(sidebar::task_row_title(theme).child(row.job_title.clone())),
    )
    .child(
        sidebar::task_row_detail()
            .text_color(theme.text_tertiary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .flex_1()
                    .child(icon(project_icon, 12.5, theme.text_tertiary))
                    .child(div().truncate().child(row.project_name.clone()))
                    .when_some(outcome.cloned(), |el, outcome| {
                        el.child("·").child(div().truncate().child(outcome))
                    }),
            )
            .when_some(time, |el, time| el.child(div().flex_none().child(time))),
    );
    sidebar::task_list_item(button)
}
