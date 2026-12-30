use super::*;
use crate::ui::ActivationExt;
use std::cell::RefCell;
use std::collections::VecDeque;
use waku_client::DaemonKey;
use waku_client::boss::{BossOperation, BossResult};
use waku_client::resources::{Reservation, ResourceSet, ResourceStatus};

#[derive(Default)]
pub(super) struct ResourcesPanel {
    hosts: HashMap<waku_client::DaemonKey, HostResources>,
}

#[derive(Default)]
struct HostResources {
    status: Option<ResourceStatus>,
    polling: bool,
    sending: bool,
    mutation: u64,
    clearing: Option<(Uuid, Instant)>,
    error: Option<String>,
    notice: Option<(Instant, String)>,
    expanded: HashMap<&'static str, bool>,
    focus: RefCell<HashMap<(&'static str, &'static str, Option<Uuid>), FocusHandle>>,
    updated: Option<Instant>,
    history: VecDeque<(Instant, String)>,
    review: Option<(Uuid, Uuid)>,
    attention_detail: Option<Uuid>,
    // Indices refer only to the snapshot installed by accept.
    blockers: HashMap<Uuid, Vec<usize>>,
    links: RefCell<HashMap<(Uuid, Uuid), FocusHandle>>,
}

const POOLS: [(&str, fn(&ResourceSet) -> u32); 3] = [
    ("desktop-input", |set| set.desktop_input),
    ("native-builds", |set| set.native_builds),
    ("resident-devices", |set| set.resident_devices),
];

fn pool_name(pool: &str) -> SharedString {
    match pool {
        "native-builds" => tr!("resources.native_builds"),
        "resident-devices" => tr!("resources.resident_devices"),
        _ => tr!("resources.desktop_input"),
    }
    .into()
}

fn resource_names(set: &ResourceSet) -> String {
    POOLS
        .iter()
        .filter(|(pool, count)| {
            count(set) > 0 && (*pool != "resident-devices" || set.exclusive.is_empty())
        })
        .map(|(pool, _)| pool_name(pool).to_string())
        .chain(set.exclusive.iter().cloned())
        .collect::<Vec<_>>()
        .join(", ")
}

fn clearable(row: &Reservation) -> bool {
    row.granted_at.is_some()
        && row.admission.is_none()
        && row.workload_pid.is_some()
        && row.workload_started.is_some()
}

fn wait_time(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, seconds / 60 % 60)
    } else if seconds >= 60 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

fn retained(row: &Reservation) -> bool {
    row.granted_at.is_some() && (row.released || row.cancelled)
}

fn waiting(row: &Reservation) -> bool {
    row.granted_at.is_none() && !row.cancelled && !row.released
}

impl HostResources {
    fn fresh(&self) -> bool {
        self.polling
            && self.error.is_none()
            && self
                .updated
                .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
    }

    fn can_stop(&self, row: &Reservation) -> bool {
        self.fresh() && !self.sending && self.clearing.is_none() && clearable(row)
    }

    fn record(&mut self, message: String) {
        self.history.push_front((Instant::now(), message));
        self.history.truncate(12);
    }

    // Only report transitions observed on this host. Resuming after the panel
    // was hidden starts a fresh baseline rather than inventing event times.
    fn accept(&mut self, mut status: ResourceStatus) {
        // Model-only admissions do not reserve host capacity.
        status.reservations.retain(|r| !r.resources.is_empty());
        status.reservations.sort_by_key(|r| r.requested_at);
        // A stop response may already show the handoff. Compare it with the
        // previous queue before replacing either the snapshot or its links.
        if let Some((id, since)) = self.clearing {
            if !status
                .reservations
                .iter()
                .any(|row| row.id == id && row.granted_at.is_some())
            {
                self.clearing = None;
                let next = status.reservations.iter().find(|row| {
                    row.granted_at.is_some()
                        && !retained(row)
                        && self.blockers.get(&row.id).is_some_and(|indices| {
                            self.status.as_ref().is_some_and(|old| {
                                indices.iter().any(|&i| old.reservations[i].id == id)
                            })
                        })
                });
                self.notice = Some((
                    Instant::now(),
                    next.map_or_else(
                        || tr!("resources.cleared"),
                        |row| tr!("resources.handoff", purpose = &row.purpose),
                    ),
                ));
            } else if since.elapsed() >= Duration::from_secs(10) {
                self.clearing = None;
                self.notice = Some((Instant::now(), tr!("resources.still_held")));
            }
        }
        self.blockers.clear();
        for request in status.reservations.iter().filter(|r| waiting(r)) {
            let matches = status
                .reservations
                .iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    (row.granted_at.is_some() && names_holder(request, row)).then_some(index)
                })
                .collect();
            self.blockers.insert(request.id, matches);
        }
        if let Some(old) = self.status.take().filter(|_| self.updated.is_some()) {
            let now: HashMap<_, _> = status.reservations.iter().map(|r| (r.id, r)).collect();
            let before: HashMap<_, _> = old.reservations.iter().map(|r| (r.id, r)).collect();
            for row in &old.reservations {
                if row.granted_at.is_some() && !now.contains_key(&row.id) {
                    self.record(tr!("resources.released", purpose = &row.purpose));
                }
            }
            for row in &status.reservations {
                if row.granted_at.is_some()
                    && before.get(&row.id).is_none_or(|r| r.granted_at.is_none())
                {
                    self.record(tr!("resources.granted", purpose = &row.purpose));
                }
            }
            for error in &status.observation_errors {
                if !old.observation_errors.contains(error) {
                    self.record(error.clone());
                }
            }
        }
        self.focus.get_mut().retain(|(_, _, id), _| {
            id.is_none_or(|id| status.reservations.iter().any(|r| r.id == id))
        });
        let present = |id| status.reservations.iter().any(|row| row.id == id);
        self.links
            .get_mut()
            .retain(|&(request, holder), _| present(request) && present(holder));
        if self
            .review
            .is_some_and(|pair| !self.links.get_mut().contains_key(&pair))
        {
            self.review = None;
        }
        self.updated = Some(Instant::now());
        self.status = Some(status);
        self.error = None;
    }

    fn control(
        &self,
        scope: &'static str,
        action: &'static str,
        id: Option<Uuid>,
        cx: &mut App,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let mut handles = self.focus.borrow_mut();
        let focus = handles
            .entry((scope, action, id))
            .or_insert_with(|| cx.focus_handle().tab_stop(true));
        div()
            .id(format!("resources-{scope}-{action}-{id:?}"))
            .track_focus(focus)
            .role(gpui::Role::Button)
            .cursor_pointer()
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(5.))
            .min_h(px(28.))
            .px(px(7.))
            .hover(|s| s.bg(theme.overlay))
            .focus_visible(|s| {
                s.bg(theme.focus_highlight())
                    .border_1()
                    .border_color(theme.accent)
            })
    }
}

fn card(theme: Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border(px(0.5))
        .border_color(theme.border)
        .bg(theme.surface)
        .p(px(4.))
}

fn secondary(theme: Theme) -> Div {
    div().text_size(px(12.)).text_color(theme.text_secondary)
}

fn line() -> Div {
    div().flex().items_center().gap(px(6.))
}

impl Waku {
    fn resources_visible(&self, key: waku_client::DaemonKey) -> bool {
        self.right_panel_visible
            && self.boss_chat_key() == Some(key)
            && self
                .right_panel_active_surface
                .and_then(|index| self.right_panel_surfaces.get(index))
                == Some(&RightPanelSurface::Resources)
    }

    fn poll_resources(&mut self, key: waku_client::DaemonKey, cx: &mut Context<Self>) {
        let host = self.boss_resources.hosts.entry(key).or_default();
        if host.polling {
            return;
        }
        host.polling = true;
        host.updated = None;
        host.notice = None;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((visible, client, mutation)) = this.update(cx, |this, _| {
                    let visible = this.resources_visible(key);
                    let host = this.boss_resources.hosts.entry(key).or_default();
                    let client = (visible && !host.sending)
                        .then(|| {
                            this.daemons
                                .supervisor(key)
                                .map(|supervisor| supervisor.client())
                        })
                        .flatten();
                    (visible, client, host.mutation)
                }) else {
                    return;
                };
                if !visible {
                    let _ = this.update(cx, |this, _| {
                        this.boss_resources.hosts.entry(key).or_default().polling = false;
                    });
                    return;
                }
                if let Some(client) = client {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            client.request(
                                Uuid::nil(),
                                Uuid::nil(),
                                waku_client::Command::Boss {
                                    operation: BossOperation::ResourceStatus,
                                },
                            )
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let host = this.boss_resources.hosts.entry(key).or_default();
                        if host.sending || host.mutation != mutation {
                            return;
                        }
                        match result {
                            Ok(waku_client::ResponsePayload::Boss {
                                result: BossResult::Resources { status },
                            }) => {
                                host.accept(status);
                            }
                            Err(error) => host.error = Some(error.to_string()),
                            _ => host.error = Some(tr!("resources.unavailable").to_string()),
                        }
                        if this.resources_visible(key) {
                            cx.notify();
                        }
                    });
                } else {
                    let _ = this.update(cx, |this, cx| {
                        if this.daemons.supervisor(key).is_none() {
                            this.boss_resources.hosts.entry(key).or_default().error =
                                Some(tr!("boss.unreachable").to_string());
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    fn clear_resource_lock(
        &mut self,
        key: waku_client::DaemonKey,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let host = self.boss_resources.hosts.entry(key).or_default();
        if !host.status.as_ref().is_some_and(|s| {
            s.reservations
                .iter()
                .any(|row| row.id == id && host.can_stop(row))
        }) {
            return;
        }
        let Some(client) = self
            .daemons
            .supervisor(key)
            .map(|supervisor| supervisor.client())
        else {
            self.show_toast(tr!("boss.unreachable"));
            return;
        };
        host.sending = true;
        host.mutation = host.mutation.wrapping_add(1);
        host.notice = Some((Instant::now(), tr!("resources.stopping")));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss {
                            operation: BossOperation::ClearResourceLock { reservation_id: id },
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let host = this.boss_resources.hosts.entry(key).or_default();
                host.sending = false;
                match result {
                    Ok(waku_client::ResponsePayload::Boss {
                        result: BossResult::Resources { status },
                    }) => {
                        host.clearing = Some((id, Instant::now()));
                        host.accept(status);
                    }
                    Err(error) => {
                        host.record(error.to_string());
                        host.notice = Some((Instant::now(), error.to_string()));
                    }
                    _ => host.notice = Some((Instant::now(), tr!("resources.unavailable"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_boss_resources(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let mut panel = div()
            .id("boss-resources")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.0))
            .text_size(px(13.0))
            .flex()
            .flex_col()
            .gap(px(12.0));
        let Some(key) = self.boss_chat_key() else {
            return panel;
        };
        let host = self.boss_resources.hosts.entry(key).or_default();
        if !host.polling {
            let weak = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.resources_visible(key) {
                        this.poll_resources(key, cx);
                    }
                });
            });
        }
        let host = &self.boss_resources.hosts[&key];
        if let Some(error) = &host.error {
            panel = panel.child(
                card(theme)
                    .border_1()
                    .border_color(theme.warning)
                    .p(px(10.))
                    .child(tr!("resources.unavailable"))
                    .child(secondary(theme).child(error.clone()))
                    .child(secondary(theme).child(tr!("resources.retry"))),
            );
        }
        let Some(status) = host.status.as_ref() else {
            return panel.when(host.error.is_none(), |el| {
                el.child(tr!("resources.loading"))
            });
        };
        let stale = !host.fresh();
        let held: Vec<_> = status
            .reservations
            .iter()
            .filter(|r| r.granted_at.is_some())
            .collect();
        let pending: Vec<_> = status.reservations.iter().filter(|r| waiting(r)).collect();

        let releasing = host.sending || host.clearing.is_some();
        let blocked_external = pending.iter().any(|r| {
            r.resources
                .exclusive
                .iter()
                .any(|d| status.external_devices.contains(d))
        });
        let retained_rows: Vec<_> = held
            .iter()
            .copied()
            .filter(|r| retained(r) && !host.clearing.is_some_and(|(id, _)| id == r.id))
            .collect();
        let needs_attention =
            blocked_external || !retained_rows.is_empty() || !status.observation_errors.is_empty();
        let (glyph, color, title) = if stale {
            (
                "icons/folder-clock.svg",
                theme.text_secondary,
                tr!("resources.last_known"),
            )
        } else if needs_attention {
            (
                "icons/circle-alert.svg",
                theme.danger,
                tr!("resources.attention"),
            )
        } else if releasing {
            (
                "icons/loader-circle.svg",
                theme.warning,
                tr!("resources.releasing"),
            )
        } else if !pending.is_empty() {
            (
                "icons/hourglass.svg",
                theme.warning,
                tr!("resources.pending", count = pending.len()),
            )
        } else {
            (
                "icons/circle-check.svg",
                theme.success,
                tr!("resources.normal"),
            )
        };
        panel = panel.child(
            line()
                .flex_none()
                .flex_wrap()
                .child(icon(glyph, 18., color))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().flex_1())
                .when_some(host.updated, |el, at| {
                    el.child(
                        secondary(theme).child(if at.elapsed().as_secs() < 4 && !stale {
                            tr!("resources.live")
                        } else {
                            tr!("resources.ago", time = wait_time(at.elapsed().as_secs()))
                        }),
                    )
                }),
        );
        if !stale {
            if let Some((_, notice)) = host
                .notice
                .as_ref()
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(10))
            {
                panel = panel.child(secondary(theme).child(notice.clone()));
            }
            for error in &status.observation_errors {
                panel = panel.child(secondary(theme).child(error.clone()));
            }
            for row in retained_rows {
                let id = row.id;
                let reviewing = host.attention_detail == Some(id);
                panel = panel.child(
                    card(theme)
                        .border_1()
                        .border_color(theme.danger)
                        .p(px(9.))
                        .gap(px(5.))
                        .child(row.purpose.clone())
                        .child(secondary(theme).child(tr!(
                            "resources.retained",
                            resources = resource_names(&row.resources)
                        )))
                        .child(
                            line()
                                .flex_wrap()
                                .child(
                                    host.control("attention", "review", Some(id), cx)
                                        .bg(theme.inverse)
                                        .text_color(theme.on_inverse)
                                        .child(tr!("resources.review"))
                                        .child(icon(
                                            if reviewing {
                                                "icons/chevron-up.svg"
                                            } else {
                                                "icons/chevron-down.svg"
                                            },
                                            13.,
                                            theme.on_inverse,
                                        ))
                                        .on_activation(cx, move |this, _, cx| {
                                            this.boss_resources
                                                .hosts
                                                .entry(key)
                                                .or_default()
                                                .attention_detail = (!reviewing).then_some(id);
                                            cx.notify();
                                        }),
                                )
                                .when(!reviewing, |el| {
                                    el.child(self.resource_ask(key, "attention", row, cx))
                                }),
                        )
                        .when(reviewing, |el| {
                            el.child(self.resource_detail(key, "attention", row, cx))
                        }),
                );
            }
        }
        if !pending.is_empty() {
            if !stale && !needs_attention {
                panel = panel.child(secondary(theme).child(tr!("resources.automatic")));
            }
            panel = panel.child(self.resource_queue(key, status, &pending, cx));
        }
        panel = panel.child(
            line()
                .flex_none()
                .justify_between()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(tr!("resources.capacity")),
                )
                .when(!stale, |el| {
                    el.child(self.render_boss_capacity_menu(key, Some(&status.policy), cx))
                }),
        );
        panel = panel.child(self.resource_capacity(key, status, &held, cx));

        for row in held
            .iter()
            .filter(|r| r.resources.resident_devices == 0 && !r.resources.exclusive.is_empty())
        {
            panel = panel.child(card(theme).child(self.resource_detail(key, "exclusive", row, cx)));
        }
        if !status.external_devices.is_empty() {
            panel = panel.child(
                card(theme)
                    .p(px(10.))
                    .gap(px(4.))
                    .child(tr!("resources.external"))
                    .children(
                        status
                            .external_devices
                            .iter()
                            .map(|d| secondary(theme).child(d.clone())),
                    ),
            );
        }
        let expanded = host.expanded.get("history") == Some(&true);
        panel = panel.child(
            host.control("history", "toggle", None, cx)
                .flex_none()
                .child(icon("icons/folder-clock.svg", 15., theme.text_secondary))
                .child(tr!("resources.history"))
                .child(div().flex_1())
                .child(icon(
                    if expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    13.,
                    theme.text_secondary,
                ))
                .on_activation(cx, move |this, _, cx| {
                    this.boss_resources
                        .hosts
                        .entry(key)
                        .or_default()
                        .expanded
                        .insert("history", !expanded);
                    cx.notify();
                }),
        );
        if expanded {
            panel = panel.child(secondary(theme).child(tr!("resources.observed")));
            for (at, message) in &host.history {
                panel = panel.child(
                    line()
                        .items_start()
                        .child(div().flex_1().min_w_0().child(message.clone()))
                        .child(secondary(theme).child(tr!(
                            "resources.ago",
                            time = wait_time(at.elapsed().as_secs())
                        ))),
                );
            }
        }
        panel
    }

    fn resource_queue(
        &self,
        key: DaemonKey,
        status: &ResourceStatus,
        pending: &[&Reservation],
        cx: &mut Context<Self>,
    ) -> Div {
        let host = &self.boss_resources.hosts[&key];
        let theme = Theme::current(cx);
        let mut queue = card(theme);
        for (index, row) in pending.iter().enumerate() {
            let reason = row.waiting_on.as_deref().unwrap_or_default();
            let external = row
                .resources
                .exclusive
                .iter()
                .find(|d| status.external_devices.contains(d));
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(8.))
                .when(index > 0, |el| {
                    el.border_t(px(0.5)).border_color(theme.border)
                })
                .child(
                    line()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(row.purpose.clone()),
                        )
                        .child(
                            secondary(theme)
                                .flex_none()
                                .child(wait_time(row.duration_seconds)),
                        ),
                )
                .child(self.resource_owner(key, row, resource_names(&row.resources), cx));
            if let Some(device) = external {
                item = item
                    .child(secondary(theme).child(tr!("resources.external_wait", device = device)))
                    .child(self.resource_ask(key, "waiting", row, cx));
            } else {
                let holders = &host.blockers[&row.id];
                if holders.is_empty() {
                    let explanation = if reason.starts_with("queued behind an earlier reservation")
                    {
                        tr!("resources.earlier")
                    } else if reason.is_empty() {
                        tr!("resources.queued")
                    } else {
                        reason.to_owned()
                    };
                    item = item.child(secondary(theme).child(explanation));
                }
                for &index in holders {
                    let holder = &status.reservations[index];
                    let id = holder.id;
                    let label = self.resource_employee(key, holder.task).map_or_else(
                        || holder.purpose.clone(),
                        |employee| format!("{} · {}", employee.handle(), holder.purpose),
                    );
                    let pair = (row.id, id);
                    let expanded = host.review == Some(pair);
                    let link = host
                        .links
                        .borrow_mut()
                        .entry(pair)
                        .or_insert_with(|| cx.focus_handle().tab_stop(true))
                        .clone();
                    item = item.child(
                        div()
                            .id(format!("review-{}-{id}", row.id))
                            .track_focus(&link)
                            .role(gpui::Role::Button)
                            .cursor_pointer()
                            .rounded(px(7.))
                            .min_h(px(26.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .focus_visible(|s| s.bg(theme.focus_highlight()))
                            .hover(|s| s.bg(theme.overlay))
                            .child(icon(
                                if expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                },
                                12.,
                                theme.info,
                            ))
                            .child(
                                secondary(theme)
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(theme.accent_text)
                                    .child(tr!("resources.held_by", purpose = label)),
                            )
                            .on_activation(cx, move |this, _, cx| {
                                this.boss_resources.hosts.entry(key).or_default().review =
                                    (!expanded).then_some(pair);
                                cx.notify();
                            }),
                    );
                    if expanded {
                        item = item.child(self.resource_detail(key, "review", holder, cx));
                    }
                }
            }
            queue = queue.child(item);
        }
        queue
    }

    fn resource_capacity(
        &self,
        key: DaemonKey,
        status: &ResourceStatus,
        held: &[&Reservation],
        cx: &mut Context<Self>,
    ) -> Div {
        let host = &self.boss_resources.hosts[&key];
        let theme = Theme::current(cx);
        let totals = [
            status.policy.desktop_input,
            status.policy.native_builds,
            status.policy.resident_devices,
        ];
        let mut capacity = card(theme);
        for ((pool, claim), total) in POOLS.into_iter().zip(totals) {
            let holders: Vec<_> = held
                .iter()
                .copied()
                .filter(|r| claim(&r.resources) > 0)
                .collect();
            let used: u64 = holders.iter().map(|r| u64::from(claim(&r.resources))).sum();
            let expanded = host.expanded.get(pool) == Some(&true);
            let free = u64::from(total).saturating_sub(used);
            let glyph = match pool {
                "desktop-input" => "icons/keyboard.svg",
                "native-builds" => "icons/package.svg",
                _ => "icons/monitor.svg",
            };
            let mut summary = line()
                .w_full()
                .flex_wrap()
                .when(self.right_panel_width >= 340., |el| {
                    el.child(icon(glyph, 15., theme.text_secondary))
                })
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(pool_name(pool)),
                )
                .child(div().flex_1());
            if self.right_panel_width >= 380. && total > 0 {
                summary = summary.child(
                    div()
                        .w(px(56.))
                        .h(px(5.))
                        .bg(theme.overlay_strong)
                        .rounded(px(2.))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative((used as f32 / total as f32).min(1.)))
                                .rounded(px(2.))
                                .bg(theme.gauge),
                        ),
                );
            }
            summary = summary
                .child(secondary(theme).child(format!("{used} / {total}")))
                .child(secondary(theme).child(if free == 0 {
                    tr!("resources.full")
                } else {
                    tr!("resources.free", count = free)
                }));
            let mut body = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(summary);
            if !expanded {
                for row in holders.iter().take(2) {
                    body = body.child(self.resource_owner(key, row, resource_state(host, row), cx));
                }
                if holders.len() > 2 {
                    body = body.child(
                        secondary(theme).child(tr!("resources.more", count = holders.len() - 2)),
                    );
                }
            }
            let mut group = div().flex().flex_col().when(pool != "desktop-input", |el| {
                el.border_t(px(0.5)).border_color(theme.border)
            });
            group = if holders.is_empty() {
                group.child(line().p(px(8.)).child(body))
            } else {
                group.child(
                    host.control(pool, "toggle", None, cx)
                        .py(px(9.))
                        .child(body)
                        .child(icon(
                            if expanded {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            },
                            13.,
                            theme.text_secondary,
                        ))
                        .on_activation(cx, move |this, _, cx| {
                            this.boss_resources
                                .hosts
                                .entry(key)
                                .or_default()
                                .expanded
                                .insert(pool, !expanded);
                            cx.notify();
                        }),
                )
            };
            if expanded {
                for row in holders {
                    group = group.child(self.resource_detail(key, pool, row, cx));
                }
            }
            capacity = capacity.child(group);
        }
        capacity
    }

    fn resource_employee(
        &self,
        key: DaemonKey,
        task: Uuid,
    ) -> Option<&waku_client::boss::BossEmployee> {
        self.boss_ui.states.get(&key).and_then(|s| {
            s.employees
                .iter()
                .chain(s.retired_employees.iter())
                .find(|e| e.session_id == task)
        })
    }

    fn resource_owner(&self, key: DaemonKey, row: &Reservation, state: String, cx: &App) -> Div {
        let employee = self.resource_employee(key, row.task);
        let mut owner = line()
            .text_size(px(12.))
            .text_color(Theme::current(cx).text_secondary);
        let name = if let Some(e) = employee {
            owner = owner.child(self.boss_avatar(&e.identity, 20., cx));
            e.handle()
        } else {
            self.state
                .sessions
                .iter()
                .find(|s| s.id == row.task)
                .map_or_else(|| row.purpose.clone(), |s| s.display_title().to_string())
        };
        owner.child(div().flex_1().min_w_0().child(format!("{name} · {state}")))
    }

    fn resource_detail(
        &self,
        key: DaemonKey,
        scope: &'static str,
        row: &Reservation,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let host = &self.boss_resources.hosts[&key];
        let session = self.state.sessions.iter().find(|s| s.id == row.task);
        let project =
            session.and_then(|s| self.state.projects.iter().find(|p| p.id == s.project_id));
        let waiters = host
            .status
            .iter()
            .flat_map(|s| {
                s.reservations.iter().filter(|r| {
                    host.blockers.get(&r.id).is_some_and(|ids| {
                        ids.iter().any(|&index| s.reservations[index].id == row.id)
                    })
                })
            })
            .map(|r| r.purpose.as_str())
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .p(px(9.))
            .gap(px(5.))
            .rounded(px(9.))
            .bg(theme.inset)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(row.purpose.clone()),
            )
            .child(self.resource_owner(key, row, resource_state(host, row), cx))
            .when_some(project, |el, p| {
                el.child(secondary(theme).child(p.display_name().to_string()))
            })
            .child(secondary(theme).child(format!(
                "{} · {}",
                resource_names(&row.resources),
                tr!(
                    "resources.held_for",
                    duration = wait_time(row.duration_seconds)
                )
            )))
            .when(!waiters.is_empty(), |el| {
                el.child(
                    secondary(theme).child(tr!("resources.waiters", tasks = waiters.join(", "))),
                )
            })
            .child(self.resource_actions(key, scope, row, cx))
    }

    fn resource_ask(
        &self,
        key: DaemonKey,
        scope: &'static str,
        row: &Reservation,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let id = row.id;
        self.boss_resources.hosts[&key]
            .control(scope, "ask", Some(row.id), cx)
            .border(px(0.5))
            .border_color(theme.border)
            .text_size(px(12.))
            .child(icon("icons/message-square.svg", 13., theme.text_secondary))
            .child(tr!("resources.ask"))
            .on_activation(cx, move |this, window, cx| {
                if this.boss_chat_key() != Some(key) {
                    return;
                }
                let Some(row) = this
                    .boss_resources
                    .hosts
                    .get(&key)
                    .and_then(|h| h.status.as_ref())
                    .and_then(|s| s.reservations.iter().find(|r| r.id == id))
                else {
                    return;
                };
                let context = tr!(
                    "resources.context",
                    purpose = &row.purpose,
                    resources = resource_names(&row.resources),
                    task = row.task.to_string(),
                    id = id.to_string()
                );
                let prompt = tr!("resources.question");
                this.stage_text_block(
                    context,
                    Some(&tr!("resources.reservation")),
                    "reservation.txt",
                    cx,
                );
                this.composer.update(cx, |input, cx| {
                    let end = input.content(cx).len();
                    let text = format!(" {prompt}");
                    input.replace_range(end..end, &text, cx);
                });
                window.focus(&this.composer_focus(cx), cx);
                this.schedule_composer_draft_save(cx);
                cx.notify();
            })
    }

    fn resource_actions(
        &self,
        key: DaemonKey,
        scope: &'static str,
        row: &Reservation,
        cx: &mut Context<Self>,
    ) -> Div {
        let host = &self.boss_resources.hosts[&key];
        let theme = Theme::current(cx);
        let task = row.task;
        let id = row.id;
        let can_clear = host.can_stop(row);
        line()
            .flex_wrap()
            .text_size(px(12.))
            .when(self.state.sessions.iter().any(|s| s.id == task), |el| {
                el.child(
                    host.control(scope, "open", Some(id), cx)
                        .border(px(0.5))
                        .border_color(theme.border)
                        .child(tr!("resources.open"))
                        .on_activation(cx, move |this, _, cx| this.select_session(task, cx)),
                )
            })
            .child(self.resource_ask(key, scope, row, cx))
            .when(can_clear, |el| {
                let purpose = row.purpose.clone();
                let resources = resource_names(&row.resources);
                el.child(
                    host.control(scope, "stop", Some(id), cx)
                        .border(px(0.5))
                        .border_color(theme.border)
                        .text_color(theme.danger)
                        .child(tr!("resources.clear"))
                        .on_activation(cx, move |_, window, cx| {
                            let answer = window.prompt(
                                gpui::PromptLevel::Warning,
                                &tr!("resources.confirm", purpose = purpose.clone()),
                                Some(&tr!(
                                    "resources.confirm_detail",
                                    resources = resources.clone()
                                )),
                                &[
                                    gpui::PromptButton::cancel(tr!("common.cancel")),
                                    gpui::PromptButton::ok(tr!("resources.confirm_action")),
                                ],
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                if answer.await.ok().map(prompt_answer_index) == Some(1) {
                                    let _ = this.update(cx, |this, cx| {
                                        this.clear_resource_lock(key, id, cx)
                                    });
                                }
                            })
                            .detach();
                        }),
                )
            })
    }
}

fn resource_state(host: &HostResources, row: &Reservation) -> String {
    if host.clearing.is_some_and(|(id, _)| id == row.id) || row.reap_signalled_at.is_some() {
        tr!("resources.releasing")
    } else if retained(row) {
        tr!("resources.still_in_use")
    } else if row.workload_pid.is_some() {
        tr!("resources.running")
    } else {
        tr!("resources.reserved")
    }
}

// The broker names tasks, not reservation IDs, in capacity diagnostics.
// Match the requested resource too: a task can hold unrelated reservations.
fn names_holder(request: &Reservation, holder: &Reservation) -> bool {
    let Some(reason) = &request.waiting_on else {
        return false;
    };
    let task = format!("task {}", holder.task);
    let a = &request.resources;
    let b = &holder.resources;
    if reason.starts_with("device ") {
        return a.exclusive.iter().any(|key| {
            b.exclusive.contains(key) && reason.starts_with(&format!("device {key} held by {task}"))
        });
    }
    // A released holder can include a semicolon in its parenthesized status.
    let reason = reason.replace("(released; ", "(released, ");
    reason.split("; ").any(|part| {
        let shares_pool = (a.native_builds > 0
            && b.native_builds > 0
            && part.starts_with("native builds "))
            || (a.desktop_input > 0 && b.desktop_input > 0 && part.starts_with("desktop input "))
            || (a.resident_devices > 0
                && b.resident_devices > 0
                && part.starts_with("resident devices "));
        shares_pool && part.contains(&task)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> Reservation {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "task": Uuid::new_v4(), "purpose": "Build preview",
            "resources": {"native_builds": 1}, "holder_pid": 1, "daemon_pid": 2,
            "workload_pid": 3, "workload_started": 4, "requested_at": 5, "deadline": 60,
            "granted_at": 6, "cancelled": false, "released": false
        }))
        .unwrap()
    }

    #[test]
    fn link_only_the_named_holder_and_recheck_before_stopping() {
        let mut host = HostResources {
            polling: true,
            ..Default::default()
        };
        let mut holder = build();
        holder.released = true;
        let other = build();
        let mut request = build();
        request.granted_at = None;
        request.waiting_on = Some(format!(
            "native builds 1/1 held by task {} (released; workload process group 3 still running)",
            holder.task
        ));
        host.accept(ResourceStatus {
            reservations: vec![other, holder.clone(), request.clone()],
            ..Default::default()
        });
        assert_eq!(host.blockers[&request.id], [1]);
        assert!(retained(&holder));
        assert!(host.can_stop(&holder));
        assert!(!host.can_stop(&request));
        host.error = Some("offline".into());
        assert!(!host.can_stop(&holder));
        host.error = None;
        host.updated = Some(Instant::now() - Duration::from_secs(12));
        assert!(!host.can_stop(&holder));
        host.clearing = Some((holder.id, Instant::now()));
        request.granted_at = Some(7);
        request.waiting_on = None;
        host.accept(ResourceStatus {
            reservations: vec![request.clone()],
            ..Default::default()
        });
        assert!(host.blockers.is_empty());
        assert!(host.clearing.is_none());
        assert_eq!(
            host.notice.unwrap().1,
            tr!("resources.handoff", purpose = &request.purpose)
        );
        assert_eq!(host.history.len(), 3);
    }
}
