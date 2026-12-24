use super::*;
use crate::ui::ActivationExt;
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
    notice: Option<SharedString>,
    expanded: HashMap<&'static str, bool>,
    focus: HashMap<(&'static str, Option<Uuid>), FocusHandle>,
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

fn capacity(used: u64, total: u32, blocked: bool, theme: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .text_color(theme.text_secondary)
        .when(blocked, |el| {
            el.child(icon("icons/x.svg", 12.0, theme.danger))
        })
        .child(format!("{used} / {total}"))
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
                                if let Some((id, since)) = host.clearing {
                                    if !status
                                        .reservations
                                        .iter()
                                        .any(|row| row.id == id && row.granted_at.is_some())
                                    {
                                        host.clearing = None;
                                        let next = host.status.as_ref().and_then(|previous| {
                                            let released = previous
                                                .reservations
                                                .iter()
                                                .find(|row| row.id == id)?;
                                            status.reservations.iter().find(|row| {
                                                POOLS.iter().any(|(_, count)| {
                                                    count(&released.resources) > 0
                                                        && count(&row.resources) > 0
                                                }) && row.granted_at.is_some()
                                                    && !row.released
                                                    && previous.reservations.iter().any(|queued| {
                                                        queued.id == row.id
                                                            && queued.granted_at.is_none()
                                                    })
                                            })
                                        });
                                        host.notice = Some(next.map_or_else(
                                            || tr!("resources.cleared").into(),
                                            |row| {
                                                tr!("resources.handoff", purpose = &row.purpose)
                                                    .into()
                                            },
                                        ));
                                    } else if since.elapsed() >= Duration::from_secs(10) {
                                        host.clearing = None;
                                        host.notice = Some(tr!("resources.still_held").into());
                                    }
                                }
                                host.focus.retain(|(_, id), _| {
                                    id.is_none_or(|id| {
                                        status.reservations.iter().any(|row| row.id == id)
                                    })
                                });
                                host.status = Some(status);
                                host.error = None;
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
        if host.sending || host.clearing.is_some() {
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
        host.notice = Some(tr!("resources.stopping").into());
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
                        host.status = Some(status);
                        host.clearing = Some((id, Instant::now()));
                    }
                    Err(error) => host.notice = Some(error.to_string().into()),
                    _ => host.notice = Some(tr!("resources.unavailable").into()),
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
        if let Some(error) = &host.error {
            panel = panel.child(div().text_color(theme.text_secondary).child(error.clone()));
        }
        let Some(status) = &host.status else {
            return panel.when(host.error.is_none(), |el| {
                el.child(tr!("resources.loading"))
            });
        };
        if let Some(notice) = &host.notice {
            panel = panel.child(div().text_color(theme.text_secondary).child(notice.clone()));
        }
        let totals = [
            status.policy.desktop_input,
            status.policy.native_builds,
            status.policy.resident_devices,
        ];
        let can_clear = host.error.is_none() && !host.sending && host.clearing.is_none();
        let held: Vec<_> = status
            .reservations
            .iter()
            .filter(|row| row.granted_at.is_some())
            .collect();
        let card = || {
            div()
                .flex_none()
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
        };
        for ((pool, claim), total) in POOLS.into_iter().zip(totals) {
            let holders: Vec<_> = held
                .iter()
                .copied()
                .filter(|row| claim(&row.resources) > 0)
                .collect();
            let used = holders
                .iter()
                .map(|row| u64::from(claim(&row.resources)))
                .sum();
            let blocked = used >= u64::from(total);
            let expanded = host.expanded.get(pool).copied().unwrap_or(blocked);
            let summary = div()
                .id(pool)
                .px(px(8.0))
                .py(px(7.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(!holders.is_empty(), |el| {
                    let focus = host
                        .focus
                        .entry((pool, None))
                        .or_insert_with(|| cx.focus_handle().tab_stop(true));
                    el.track_focus(focus)
                        .cursor_pointer()
                        .focus_visible(|el| el.bg(theme.overlay_strong))
                        .hover(|el| el.bg(theme.overlay))
                        .child(icon(
                            if expanded {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            },
                            12.0,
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
                        })
                })
                .child(
                    div()
                        .flex_1()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(pool_name(pool)),
                )
                .child(capacity(used, total, blocked, theme));
            let mut group = card().id(format!("resource-pool-{pool}")).child(summary);
            if expanded {
                for row in holders {
                    group = group.child(render_holder(
                        row,
                        host.focus
                            .entry((pool, Some(row.id)))
                            .or_insert_with(|| cx.focus_handle().tab_stop(true))
                            .clone(),
                        can_clear,
                        key,
                        theme,
                        cx,
                    ));
                }
            }
            panel = panel.child(group);
        }
        for row in held.into_iter().filter(|row| {
            row.resources.resident_devices == 0 && !row.resources.exclusive.is_empty()
        }) {
            panel = panel.child(
                card()
                    .child(
                        div()
                            .p(px(8.0))
                            .flex()
                            .gap(px(6.0))
                            .child(div().flex_1().child(row.resources.exclusive.join(", ")))
                            .child(capacity(1, 1, true, theme)),
                    )
                    .child(render_holder(
                        row,
                        host.focus
                            .entry(("exclusive", Some(row.id)))
                            .or_insert_with(|| cx.focus_handle().tab_stop(true))
                            .clone(),
                        can_clear,
                        key,
                        theme,
                        cx,
                    )),
            );
        }
        let pending: Vec<_> = status
            .reservations
            .iter()
            .filter(|row| row.granted_at.is_none() && !row.cancelled && !row.released)
            .collect();
        let mut queue = div().flex().flex_col().gap(px(5.0)).child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(tr!("resources.pending", count = pending.len())),
        );
        for row in pending {
            queue = queue.child(
                card()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .child(row.purpose.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(div().flex_1().child(resource_names(&row.resources)))
                            .child(div().flex_none().child(wait_time(row.duration_seconds))),
                    ),
            );
        }
        panel = panel.child(queue);
        if !status.external_devices.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(tr!("resources.external"))
                    .children(status.external_devices.iter().map(|device| {
                        card()
                            .p(px(8.0))
                            .flex()
                            .gap(px(6.0))
                            .child(div().flex_1().child(device.clone()))
                            .child(capacity(1, 1, true, theme))
                    })),
            );
        }
        panel.children(
            status
                .observation_errors
                .iter()
                .map(|error| div().text_color(theme.text_secondary).child(error.clone())),
        )
    }
}

fn render_holder(
    row: &Reservation,
    focus: FocusHandle,
    can_clear: bool,
    key: waku_client::DaemonKey,
    theme: Theme,
    cx: &mut Context<Waku>,
) -> Div {
    let id = row.id;
    let purpose = row.purpose.clone();
    let resources = resource_names(&row.resources);
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(8.0))
        .bg(theme.inset)
        .border_t_1()
        .border_color(theme.border)
        .child(row.purpose.clone())
        .when(!row.resources.exclusive.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .child(row.resources.exclusive.join(", ")),
            )
        })
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_secondary)
                .child(tr!(
                    "resources.held_for",
                    duration = wait_time(row.duration_seconds)
                )),
        )
        .when(can_clear && clearable(row), |el| {
            el.child(
                div().flex().justify_end().child(
                    div()
                        .id(id.to_string())
                        .track_focus(&focus)
                        .cursor_pointer()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(theme.border)
                        .px(px(6.0))
                        .py(px(4.0))
                        .focus_visible(|el| el.border_color(theme.accent))
                        .hover(|el| el.bg(theme.overlay))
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
                ),
            )
        })
}
