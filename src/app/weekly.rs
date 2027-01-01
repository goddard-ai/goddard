//! Device-local recap. Only identifiers, activity metadata and timings enter this file, never transcript content.
use super::*;
use crate::ui::style::{DesktopStyle, TextRole};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use waku_protocol::boss::{BossOutcome, OutcomeState};

gpui::actions!(weekly_insights, [DismissWeekly, ActivateWeekly]);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("escape", DismissWeekly, Some("WeeklyInsights")),
        gpui::KeyBinding::new("enter", ActivateWeekly, Some("WeeklyInsights")),
        gpui::KeyBinding::new("space", ActivateWeekly, Some("WeeklyInsights")),
    ]);
}

const WEEK: u64 = 604800;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
enum Work {
    #[default]
    Unclassified,
    Boss,
    Goal,
    Task,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
enum Attention {
    #[default]
    AtFinish,
    Internal,
    PendingGoal(Uuid),
    Ready(u64),
}

#[derive(Clone, Serialize, Deserialize)]
struct Reply {
    task: Uuid,
    start: u64,
    end: u64,
    viewed: Option<u64>,
    completed: bool,
    #[serde(default)]
    work: Work,
    #[serde(default)]
    attention: Attention,
}
#[derive(Clone, Serialize, Deserialize)]
struct History {
    since: u64,
    next: u64,
    enabled: bool,
    replies: Vec<Reply>,
    #[serde(default)]
    goals: Vec<u64>,
    #[serde(default)]
    outcomes: HashMap<Uuid, u64>,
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
            goals: vec![],
            outcomes: HashMap::new(),
            waiting: HashMap::new(),
            waits: vec![],
        }
    }
    fn due(&self, now: u64) -> bool {
        self.enabled && now >= self.next
    }
    fn cutoff(&self, now: u64) -> u64 {
        self.since.max(now.saturating_sub(16 * 86400))
    }

    fn observe_outcomes(&mut self, outcomes: &[BossOutcome], now: u64) -> bool {
        let cutoff = self.cutoff(now);
        let before = self.outcomes.len();
        for outcome in outcomes {
            // Replayed snapshots and reopened outcomes belong to the first completion.
            let first = outcome
                .history
                .iter()
                .find(|event| event.state == OutcomeState::Completed)
                .map(|event| event.at)
                .or_else(|| {
                    (outcome.state == OutcomeState::Completed)
                        .then_some(outcome.completed_at)
                        .flatten()
                });
            if let Some(at) = first.filter(|at| (cutoff..=now).contains(at)) {
                self.outcomes.entry(outcome.id).or_insert(at);
            }
        }
        self.outcomes.len() != before
    }

    fn prune(&mut self, now: u64) {
        let cutoff = self.cutoff(now);
        self.outcomes.retain(|_, end| *end >= cutoff);
        self.goals.retain(|end| *end >= cutoff);
        self.replies.retain(|r| r.end >= cutoff);
        self.waits.retain(|&(_, _, end)| end >= cutoff);
        self.waiting.retain(|_, start| *start >= cutoff);
    }
    fn goal_stopped(
        &mut self,
        task: Uuid,
        turn: Option<Uuid>,
        completed: bool,
        visible: bool,
        now: u64,
    ) {
        if completed {
            self.goals.push(now);
        }
        if let Some(reply) = self.replies.iter_mut().rev().find(|r| r.task == task)
            && matches!(reply.attention, Attention::PendingGoal(id) if Some(id) == turn)
        {
            reply.attention = Attention::Ready(now);
            reply.viewed = visible.then_some(now);
        }
    }

    fn viewed(&mut self, id: Uuid, now: u64) -> bool {
        let mut changed = false;
        for r in &mut self.replies {
            if r.task == id
                && r.viewed.is_none()
                && matches!(r.attention, Attention::AtFinish | Attention::Ready(_))
            {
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
    boss: u64,
    goal: u64,
    task: u64,
    unclassified: u64,
    goals: usize,
    outcomes: usize,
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
        p.outcomes = h
            .outcomes
            .values()
            .filter(|end| (from..to).contains(*end))
            .count();
        p.goals = h
            .goals
            .iter()
            .filter(|end| (from..to).contains(*end))
            .count();
        for r in &h.replies {
            let mut work = overlap(r.start, r.end);
            if let Some(intervals) = waits.get(&r.task) {
                for &(start, end) in intervals {
                    work = work.saturating_sub(overlap(start.max(r.start), end.min(r.end)));
                }
            }
            p.work += work;
            match r.work {
                Work::Boss => p.boss += work,
                Work::Goal => p.goal += work,
                Work::Task => p.task += work,
                Work::Unclassified => p.unclassified += work,
            }
            if r.completed && (from..to).contains(&r.end) {
                p.tasks.insert(r.task);
            }
            let ready = match r.attention {
                Attention::AtFinish => r.end,
                Attention::Ready(time) => time,
                Attention::Internal | Attention::PendingGoal(_) => continue,
            };
            if !(from..to).contains(&ready) {
                continue;
            }
            if let Some(view) = r.viewed {
                let delay = view.saturating_sub(ready);
                p.views += 1;
                p.delay += delay;
                if let Some(day) = p.daily.get_mut((date(ready) - first).num_days() as usize) {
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
    starts: HashMap<Uuid, (Uuid, bool)>,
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
            starts: HashMap::new(),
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
    pub(super) fn observe_outcomes(&mut self, outcomes: &[BossOutcome]) {
        if self.history.observe_outcomes(outcomes, unix_time()) {
            self.save();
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
    pub(super) fn begin(&mut self, session: &AgentSession, turn: Uuid, pursuit: bool) {
        if !session.incognito {
            let goal = pursuit
                || session
                    .thread_goal
                    .as_ref()
                    .is_some_and(|g| g.status == crate::model::ThreadGoalStatus::Active);
            self.starts.insert(session.id, (turn, goal));
        }
    }
}

impl Waku {
    fn weekly_visible(&self, task: Uuid) -> bool {
        self.task_read_visits
            .iter()
            .flatten()
            .any(|(id, _, _, _)| *id == task)
    }

    pub(super) fn weekly_goal_stopped(&mut self, task: Uuid, completed: bool) {
        if self.session_incognito(task) {
            return;
        }
        let now = unix_time();
        let visible = self.weekly_visible(task);
        let turn = self
            .state
            .sessions
            .iter()
            .find(|s| s.id == task)
            .and_then(|s| s.turns.last())
            .map(|t| t.id);
        self.weekly
            .history
            .goal_stopped(task, turn, completed, visible, now);
        self.weekly.save();
    }

    pub(super) fn weekly_finish(&mut self, task: Uuid, completed: bool, quiet: bool) {
        let started_goal = self.weekly.starts.remove(&task);
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|s| s.id == task && !s.incognito)
        else {
            return;
        };
        let Some(turn) = session.turns.last() else {
            return;
        };
        let active = session
            .thread_goal
            .as_ref()
            .is_some_and(|g| g.status == crate::model::ThreadGoalStatus::Active);
        let boss = session.boss_managed
            || self.session_is_employee(session)
            || self.boss_session_identity(task).is_some()
            || self.boss_ui.request_sessions.contains(&task);
        let work = if boss {
            Work::Boss
        } else if started_goal
            .filter(|(id, _)| *id == turn.id)
            .map_or(active, |(_, goal)| goal)
        {
            Work::Goal
        } else {
            Work::Task
        };
        let attention = if session.internal_research
            || quiet
            || (completed && self.boss_owns_completion_alert(session))
            || !session.queued_messages.is_empty()
        {
            Attention::Internal
        } else if active && completed {
            Attention::PendingGoal(turn.id)
        } else {
            Attention::AtFinish
        };
        let end = unix_time();
        let viewed =
            (matches!(attention, Attention::AtFinish) && self.weekly_visible(task)).then_some(end);
        self.weekly.history.replies.push(Reply {
            task,
            start: turn.started_at,
            end,
            completed,
            viewed,
            work,
            attention,
        });
        self.weekly.save();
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
        let metric = |indent: bool, label: &'static str, f: fn(&Period) -> String| {
            row()
                .child(div().flex_1().when(indent, |el| el.pl_4()).child(label))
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
                                    "Time to open a reply once it’s ready. {} viewed, {} still unseen.",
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
                    .child(metric(false, "Tasks worked on", |p| p.tasks.len().to_string()))
                    .child(metric(false, "Goals completed", |p| p.goals.to_string()))
                    .child(metric(false, "Boss outcomes completed", |p| p.outcomes.to_string()))
                    .child(metric(false, "Agent work", |p| duration(p.work)))
                    .child(metric(true, "Boss work", |p| duration(p.boss)))
                    .child(metric(true, "Goal work", |p| duration(p.goal)))
                    .child(metric(true, "Task work", |p| duration(p.task)))
                    .when(p.unclassified > 0 || d.previous.as_ref().is_some_and(|q| q.unclassified > 0), |el| el.child(metric(true, "Unclassified", |p| duration(p.unclassified))))
                    .child(metric(false, "Waiting for your input", |p| duration(p.wait))),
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
    fn weekly_counts_each_boss_outcome_in_its_first_completion_week() {
        use waku_protocol::boss::{OutcomeTransition, PlanActor};
        let now = unix_time();
        let mut h = History::new(now - 2 * WEEK);
        let mut outcome: BossOutcome = serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "outcome": "Ship", "createdAt": h.since
        }))
        .unwrap();
        assert!(!h.observe_outcomes(&[outcome.clone()], now));
        outcome.state = OutcomeState::Completed;
        outcome.completed_at = Some(now);
        for (state, at) in [
            (OutcomeState::Completed, now - WEEK),
            (OutcomeState::Open, now - 60),
            (OutcomeState::Completed, now),
        ] {
            outcome.history.push(OutcomeTransition {
                state,
                at,
                actor: PlanActor::Boss,
            });
        }
        let mut legacy = outcome.clone();
        legacy.id = Uuid::new_v4();
        legacy.history.clear();
        let snapshot = [outcome, legacy];
        assert!(h.observe_outcomes(&snapshot, now));
        let mut restored: History =
            serde_json::from_value(serde_json::to_value(h).unwrap()).unwrap();
        assert!(!restored.observe_outcomes(&snapshot, now));
        let first = date(now) - chrono::Days::new(6);
        assert_eq!(Period::collect(&restored, first, now).outcomes, 1);
        assert_eq!(
            Period::collect(&restored, first - chrono::Days::new(7), now).outcomes,
            1
        );
        restored.prune(now + 17 * 86400);
        assert!(restored.outcomes.is_empty());
        assert!(!restored.observe_outcomes(&snapshot, now + 17 * 86400));
    }

    #[test]
    fn weekly_only_final_goal_result_needs_a_view_and_all_work_counts() {
        let now = unix_time();
        let id = Uuid::new_v4();
        let turn = Uuid::new_v4();
        let mut h = History::new(now - 600);
        for (work, attention, end) in [
            (Work::Boss, Attention::Internal, now - 300),
            (
                Work::Goal,
                Attention::PendingGoal(Uuid::new_v4()),
                now - 200,
            ),
            (Work::Goal, Attention::PendingGoal(turn), now - 100),
        ] {
            h.replies.push(Reply {
                task: id,
                start: end - 60,
                end,
                viewed: None,
                completed: true,
                work,
                attention,
            });
        }
        h.waits.push((id, now - 140, now - 120));
        let first = date(now) - chrono::Days::new(6);
        assert!(!h.viewed(id, now - 90));
        assert_eq!(Period::collect(&h, first, now).unread, 0);
        h.goal_stopped(id, Some(turn), true, false, now - 60);
        assert_eq!(Period::collect(&h, first, now).unread, 1);
        assert!(h.viewed(id, now));
        let p = Period::collect(&h, first, now);
        assert_eq!((p.tasks.len(), p.goals, p.views, p.delay), (1, 1, 1, 60));
        assert_eq!(
            (p.work, p.boss, p.goal, p.task, p.wait),
            (160, 60, 100, 0, 20)
        );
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
                work: Work::Task,
                attention: Attention::AtFinish,
            });
        }
        assert!(h.viewed(id, now - 100));
        // A pre-breakdown reply retains its time without claiming it was Task work.
        let mut saved = serde_json::to_value(&h).unwrap();
        let legacy = saved["replies"][0].as_object_mut().unwrap();
        legacy.remove("work");
        legacy.remove("attention");
        saved.as_object_mut().unwrap().remove("goals");
        saved.as_object_mut().unwrap().remove("outcomes");
        let mut restored: History = serde_json::from_value(saved).unwrap();
        assert!(!restored.viewed(id, now));
        restored.waits.push((id, now - 215, now - 205));
        restored.waiting.insert(id, now - 45);
        let p = Period::collect(&restored, date(now) - chrono::Days::new(6), now);
        assert_eq!((p.views, p.delay, p.unread), (2, 300, 1));
        assert_eq!((p.tasks.len(), p.work, p.wait), (2, 80, 55));
        assert_eq!((p.task, p.unclassified), (50, 30));
        restored.prune(now + 17 * 86400);
        assert!(restored.replies.is_empty() && restored.waiting.is_empty());
    }
}
