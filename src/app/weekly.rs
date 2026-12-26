//! Device-local recap. Only task IDs and timings enter this file, never transcript content.
use super::*;
use crate::ui::style::{DesktopStyle, TextRole};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};

gpui::actions!(weekly_insights, [DismissWeekly, ActivateWeekly]);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("escape", DismissWeekly, Some("WeeklyInsights")),
        gpui::KeyBinding::new("enter", ActivateWeekly, Some("WeeklyInsights")),
        gpui::KeyBinding::new("space", ActivateWeekly, Some("WeeklyInsights")),
    ]);
}

const WEEK: u64 = 604800;

#[derive(Clone, Serialize, Deserialize)]
struct Reply {
    task: Uuid,
    start: u64,
    end: u64,
    viewed: Option<u64>,
    completed: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct History {
    since: u64,
    next: u64,
    enabled: bool,
    replies: Vec<Reply>,
    waiting: HashMap<Uuid, u64>,
    waits: Vec<(Uuid, u64, u64)>,
}

impl History {
    fn new(now: u64) -> Self {
        Self {
            since: now,
            next: now + WEEK,
            enabled: true,
            replies: vec![],
            waiting: HashMap::new(),
            waits: vec![],
        }
    }
    fn due(&self, now: u64) -> bool {
        self.enabled && now >= self.next
    }
    fn prune(&mut self, now: u64) {
        let cutoff = now.saturating_sub(16 * 86400);
        self.replies.retain(|r| r.end >= cutoff);
        self.waits.retain(|&(_, _, end)| end >= cutoff);
        self.waiting.retain(|_, start| *start >= cutoff);
    }
    fn viewed(&mut self, id: Uuid, now: u64) -> bool {
        let mut changed = false;
        for r in &mut self.replies {
            if r.task == id && r.viewed.is_none() {
                r.viewed = Some(now.max(r.end));
                changed = true;
            }
        }
        changed
    }
}

#[derive(Default)]
struct Period {
    tasks: HashSet<Uuid>,
    work: u64,
    wait: u64,
    views: u64,
    delay: u64,
    unread: u64,
    daily: [(u64, u64); 7],
}

fn date(seconds: u64) -> NaiveDate {
    chrono::DateTime::from_timestamp(seconds as i64, 0)
        .unwrap_or_default()
        .with_timezone(&Local)
        .date_naive()
}
impl Period {
    fn collect(h: &History, first: NaiveDate, now: u64) -> Self {
        let mut p = Self::default();
        let midnight = |day: NaiveDate| {
            day.and_hms_opt(0, 0, 0)
                .unwrap()
                .and_local_timezone(Local)
                .earliest()
                .map(|t| t.timestamp() as u64)
                .unwrap_or_else(|| day.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() as u64)
        };
        let from = midnight(first).max(h.since);
        let to = midnight(first + chrono::Days::new(7)).min(now + 1);
        let overlap = |start: u64, end: u64| end.min(to).saturating_sub(start.max(from));
        // A turn stays running during approval and question prompts.
        // Exclude only waits that overlap this task's measured work.
        let mut waits = HashMap::<Uuid, Vec<(u64, u64)>>::new();
        for &(id, start, end) in &h.waits {
            p.wait += overlap(start, end);
            waits.entry(id).or_default().push((start, end));
        }
        for r in &h.replies {
            let mut work = overlap(r.start, r.end);
            if let Some(intervals) = waits.get(&r.task) {
                for &(start, end) in intervals {
                    work = work.saturating_sub(overlap(start.max(r.start), end.min(r.end)));
                }
            }
            p.work += work;
            if !(from..to).contains(&r.end) {
                continue;
            }
            if r.completed {
                p.tasks.insert(r.task);
            }
            if let Some(view) = r.viewed {
                let delay = view.saturating_sub(r.end);
                p.views += 1;
                p.delay += delay;
                if let Some(day) = p.daily.get_mut((date(r.end) - first).num_days() as usize) {
                    day.0 += delay;
                    day.1 += 1;
                }
            } else {
                p.unread += 1;
            }
        }

        for &start in h.waiting.values() {
            p.wait += overlap(start, now);
        }
        p
    }
}

pub(super) struct Weekly {
    history: History,
    writer: Option<std::sync::mpsc::Sender<History>>,
    pub(super) dialog: Option<Dialog>,
}
pub(super) struct Dialog {
    restore: Option<FocusHandle>,
    done: FocusHandle,
    toggle: FocusHandle,
    first: NaiveDate,
    current: Period,
    previous: Option<Period>,
}
impl Weekly {
    pub(super) fn load(store: &StateStore) -> Self {
        let now = unix_time();
        let mut result = Self {
            history: History::new(now),
            writer: None,
            dialog: None,
        };
        if store.is_auxiliary() || cfg!(test) {
            return result;
        }
        let path = store
            .remote_catalogs_path()
            .with_file_name("weekly-insights.json");
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(history) => result.history = history,
                Err(_) => {
                    eprintln!("Cannot parse weekly insights");
                    return result;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("Cannot load weekly insights: {e}");
                return result;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel::<History>();
        std::thread::spawn(move || {
            let tmp = path.with_extension("tmp");
            while let Ok(mut snapshot) = rx.recv() {
                for newer in rx.try_iter() {
                    snapshot = newer;
                }
                let save = || -> std::io::Result<()> {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&tmp, serde_json::to_vec(&snapshot)?)?;
                    std::fs::rename(&tmp, &path)
                };
                if let Err(e) = save() {
                    eprintln!("Cannot save weekly insights: {e}");
                }
            }
        });
        result.writer = Some(tx);
        result.save();
        result
    }
    fn save(&mut self) {
        self.history.prune(unix_time());
        if let Some(writer) = &self.writer {
            let _ = writer.send(self.history.clone());
        }
    }
    pub(super) fn view(&mut self, id: Uuid) {
        if self.history.viewed(id, unix_time()) {
            self.save();
        }
    }
    pub(super) fn wait(&mut self, id: Uuid) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.history.waiting.entry(id) {
            e.insert(unix_time());
            self.save();
        }
    }
    pub(super) fn answered(&mut self, id: Uuid) {
        if let Some(start) = self.history.waiting.remove(&id) {
            self.history.waits.push((id, start, unix_time()));
            self.save();
        }
    }
    pub(super) fn finish(&mut self, task: Uuid, start: u64, completed: bool, visible: bool) {
        let end = unix_time();
        self.history.replies.push(Reply {
            task,
            start,
            end,
            completed,
            viewed: visible.then_some(end),
        });
        self.save();
    }
}
fn duration(s: u64) -> String {
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s / 60 % 60)
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

impl Waku {
    pub(super) fn maybe_weekly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let h = &self.weekly.history;
        if self.weekly.writer.is_some()
            && h.due(unix_time())
            && window.is_window_active()
            && !self.keyboard_owning_overlay_open()
            && self.settings_page.is_none()
        {
            self.open_weekly(window, cx);
            self.weekly.history.next = unix_time() + WEEK;
            self.weekly.save();
        }
    }
    pub(super) fn open_weekly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = unix_time();
        let first = date(now) - chrono::Days::new(6);
        let h = &self.weekly.history;
        let previous = first - chrono::Days::new(7);
        let dialog = Dialog {
            first,
            restore: window.focused(cx),
            done: cx.focus_handle(),
            toggle: cx.focus_handle(),
            current: Period::collect(h, first, now),
            previous: (date(h.since) <= previous).then(|| Period::collect(h, previous, now)),
        };
        window.focus(&dialog.done, cx);
        self.weekly.dialog = Some(dialog);
        cx.notify();
    }
    fn weekly_action(&mut self, toggle: bool, window: &mut Window, cx: &mut Context<Self>) {
        if toggle {
            self.weekly.history.enabled = !self.weekly.history.enabled;
            self.weekly.history.next = unix_time() + WEEK;
            self.weekly.save();
        } else if let Some(d) = self.weekly.dialog.take() {
            window.focus(&d.restore.unwrap_or_else(|| self.composer_focus(cx)), cx);
        }
        cx.notify();
    }
    pub(super) fn render_weekly(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.weekly.dialog.as_ref()?;
        let t = Theme::current(cx);
        let p = &d.current;
        let avg = p.delay.checked_div(p.views);
        let delta = avg
            .zip(
                d.previous
                    .as_ref()
                    .and_then(|q| q.delay.checked_div(q.views)),
            )
            .map(|(a, b)| match a.cmp(&b) {
                std::cmp::Ordering::Equal => "Same as last week".to_owned(),
                std::cmp::Ordering::Less => format!("{} faster than last week", duration(b - a)),
                std::cmp::Ordering::Greater => format!("{} slower than last week", duration(a - b)),
            })
            .unwrap_or_default();
        let row = || div().flex().items_center().justify_between().w_full();
        let daily = p.daily.map(|(s, n)| s.checked_div(n));
        let peak = daily.iter().flatten().copied().max().unwrap_or(1).max(1);
        let chart = row()
            .items_end()
            .children(daily.into_iter().enumerate().map(|(i, value)| {
                let day = d.first + chrono::Days::new(i as u64);
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .child(
                        value
                            .map(|s| {
                                if s < 60 {
                                    format!("{s}s")
                                } else if s < 3600 {
                                    format!("{}m", s / 60)
                                } else {
                                    format!("{}h", s / 3600)
                                }
                            })
                            .unwrap_or_else(|| "—".into()),
                    )
                    .child(div().w(px(26.)).rounded_t(px(4.)).bg(t.info).h(px(
                        value.map_or(0., |s| (60. * s as f32 / peak as f32).max(2.)),
                    )))
                    .child(day.format("%a").to_string())
            }));
        let metric = |label: &'static str, f: fn(&Period) -> String| {
            row()
                .child(div().flex_1().child(label))
                .child(div().w(px(100.)).text_right().child(f(p)))
                .child(
                    div()
                        .w(px(100.))
                        .text_right()
                        .text_color(t.text_secondary)
                        .child(d.previous.as_ref().map(f).unwrap_or_else(|| "—".into())),
                )
        };
        let control = |toggle: bool| {
            div()
                .id(if toggle { "weekly-auto" } else { "weekly-done" })
                .track_focus(if toggle { &d.toggle } else { &d.done })
                .tab_index(if toggle { 0 } else { 1 })
                .rounded(px(8.))
                .px_3()
                .py_2()
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_2()
                .when(toggle, |el| {
                    el.child(
                        div()
                            .size(px(16.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(t.text_secondary)
                            .when(self.weekly.history.enabled, |b| {
                                b.child(icon("icons/check.svg", 14., t.text))
                            }),
                    )
                })
                .when(!toggle, |el| el.bg(t.text).text_color(t.composer))
                .child(if toggle { "Show every 7 days" } else { "Done" })
                .hover(|s| s.opacity(0.8))
                .focus_visible(|s| s.border_2().border_color(t.info))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.weekly_action(toggle, window, cx)),
                )
                .on_action(cx.listener(move |this, _: &ActivateWeekly, window, cx| {
                    this.weekly_action(toggle, window, cx);
                }))
        };
        let card = div()
            .id("weekly-card")
            .key_context("WeeklyInsights")
            .on_action(cx.listener(|this, _: &DismissWeekly, window, cx| {
                this.weekly_action(false, window, cx);
            }))
            .tab_group()
            .tab_stop(false)
            .overflow_y_scroll()
            .max_h_full()
            .w_full()
            .max_w(px(520.))
            .rounded(px(18.))
            .bg(t.composer)
            .shadow_xl()
            .text_color(t.text)
            .text_size(sp(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .child(
                        row()
                            .child(div().text_size(sp(21.)).child("Your week in Goddard"))
                            .child(div().text_color(t.text_secondary).child(format!(
                                "{} – {}",
                                d.first.format("%b %-d"),
                                (d.first + chrono::Days::new(6)).format("%b %-d, %Y")
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .rounded(px(12.))
                            .bg(t.overlay)
                            .p_4()
                            .child("Average time to first view")
                            .child(
                                row()
                                    .child(
                                        div()
                                            .text_size(sp(32.))
                                            .child(avg.map(duration).unwrap_or_else(|| "—".into())),
                                    )
                                    .child(div().text_color(t.text_secondary).child(delta)),
                            )
                            .child(chart)
                            .child(div().ui_text(TextRole::Description).text_color(t.text_secondary).child(
                                format!(
                                    "From task idle to first view. {} viewed, {} still unseen.",
                                    p.views, p.unread
                                ),
                            )),
                    )
                    .child(
                        row()
                            .text_color(t.text_secondary)
                            .child(div().flex_1().child("Activity"))
                            .child(div().w(px(100.)).text_right().child("This week"))
                            .child(div().w(px(100.)).text_right().child("Last week")),
                    )
                    .child(metric("Tasks completed", |p| p.tasks.len().to_string()))
                    .child(metric("Agent work", |p| duration(p.work)))
                    .child(metric("Waiting for your input", |p| duration(p.wait))),
            )
            .child(
                row()
                    .border_t_1()
                    .border_color(t.separator)
                    .p_3()
                    .child(control(true))
                    .child(
                        div()
                            .text_color(t.text_secondary)
                            .ui_text(TextRole::Detail)
                            .child("Only on this device"),
                    )
                    .child(control(false)),
            );
        let layer = div()
            .id("weekly-layer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::hsla(0., 0., 0., 0.32))
            .p_4()
            .flex()
            .items_center()
            .justify_center()
            .child(card);
        Some(gpui::deferred(layer).with_priority(4).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weekly_schedule_survives_restart_and_respects_opt_out() {
        let mut h = History::new(123);
        assert!(!h.due(122 + WEEK));
        assert!(h.due(123 + WEEK));
        h.enabled = false;
        let restored: History = serde_json::from_slice(&serde_json::to_vec(&h).unwrap()).unwrap();
        assert!(!restored.due(123 + 2 * WEEK));
    }

    #[test]
    fn weekly_first_view_is_once_per_reply_and_unseen_is_separate() {
        let now = unix_time();
        let id = Uuid::new_v4();
        let mut h = History::new(now - 86400);
        assert_eq!(h.next, h.since + 7 * 86400);
        for (task, end) in [
            (id, now - 300),
            (id, now - 200),
            (Uuid::new_v4(), now - 150),
        ] {
            h.replies.push(Reply {
                task,
                start: end - 30,
                end,
                viewed: None,
                completed: true,
            });
        }
        assert!(h.viewed(id, now - 100));
        let mut restored: History =
            serde_json::from_slice(&serde_json::to_vec(&h).unwrap()).unwrap();
        assert!(!restored.viewed(id, now));
        restored.waits.push((id, now - 215, now - 205));
        restored.waiting.insert(id, now - 45);
        let p = Period::collect(&restored, date(now) - chrono::Days::new(6), now);
        assert_eq!((p.views, p.delay, p.unread), (2, 300, 1));
        assert_eq!((p.tasks.len(), p.work, p.wait), (2, 80, 55));
        restored.prune(now + 17 * 86400);
        assert!(restored.replies.is_empty() && restored.waiting.is_empty());
    }
}
