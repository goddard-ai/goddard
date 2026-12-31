//! Reviewer controls inside the existing QA window.
#[path = "guided_checklist.rs"]
mod checklist;
use super::reviewer_flow::*;
use super::*;
use checklist::QueueRow;
use std::rc::Rc;

use gpui::{AnyView, EventEmitter, FocusHandle, ListAlignment, ListState, list};

pub(super) fn navigate_tab(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let mut modifiers = event.keystroke.modifiers;
    let backwards = std::mem::take(&mut modifiers.shift);
    if event.keystroke.key != "tab" || modifiers.modified() {
        return;
    }
    if backwards {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    cx.stop_propagation();
}

#[derive(Clone)]
pub(super) enum Action {
    Start(CheckKey, StartKind),
    Reopen(CheckKey),
    Retest(CheckKey),
    ViewReport(CheckKey),
    ReviewResult(Attempt),
    ShowGuidance(Attempt),
    Retry(Attempt),
    VerifyManualSetup(Attempt),
    RetryRecovery,
    RetryPromotion(Uuid),
    ReviewPromotionAgain(Uuid),
    Done(Attempt),
    ReportIssue(Attempt),
    Later(Attempt),
    Pause(Attempt),
    Undo(Attempt),
    Promote(Promotion),
    Refresh,
    OpenTarget(Attempt),
    SaveSettings(QaConfig),
    EndSession,
    ReturnToWork,
    NextBatch,
    RetryCleanup,
}

#[derive(Clone)]
pub(super) struct Request {
    pub id: Uuid,
    pub scope: ReviewScope,
    pub action: Action,
}

pub(super) struct GuidedShell {
    snapshot: Snapshot,
    selected: Option<usize>,
    completed_open: bool,
    rows: Rc<[QueueRow]>,
    group_progress: Rc<[String]>,
    selectable: Vec<usize>,
    list: ListState,
    results_list: ListState,
    list_focus: FocusHandle,
    detail_focus: FocusHandle,
    passed: usize,
    all_passed: bool,
    has_runnable: bool,
    pending: bool,
    generation: u64,
    report: Option<(Attempt, AnyView)>,
}

impl EventEmitter<Request> for GuidedShell {}

impl GuidedShell {
    pub fn new(snapshot: Snapshot, cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            snapshot,
            selected: None,
            completed_open: false,
            rows: Rc::from([]),
            group_progress: Rc::from([]),
            selectable: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(280.)),
            results_list: ListState::new(0, ListAlignment::Top, px(280.)),
            list_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            detail_focus: cx.focus_handle(),
            passed: 0,
            all_passed: false,
            has_runnable: false,
            pending: false,
            generation: 0,
            report: None,
        };
        shell.rebuild_queue();
        shell.sync_results_list(true);
        shell
    }

    pub fn set_report(&mut self, attempt: Attempt, editor: AnyView, cx: &mut Context<Self>) {
        self.report = Some((attempt, editor));
        cx.notify();
    }

    /// Publish the authoritative update on the window thread. The caller knows
    /// whether the shell is visible or an auxiliary view covers it.
    pub fn update_review(
        &mut self,
        mut snapshot: Snapshot,
        update: Update,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_scope = snapshot.scope == self.snapshot.scope;
        let landing = landing(
            &self.snapshot,
            &snapshot,
            update,
            visible && window.is_window_active(),
        );
        let previous_selection = self
            .selected
            .and_then(|index| self.snapshot.checks.get(index));
        self.selected = if same_scope && !matches!(update, Update::Restored) {
            previous_selection.and_then(|selected| {
                snapshot
                    .checks
                    .iter()
                    .position(|check| check.key == selected.key)
            })
        } else {
            self.completed_open = false;
            None
        };
        if matches!(update, Update::Restored) && matches!(landing, Landing::Checklist) {
            snapshot.notice = Some("Session restored".into());
        }
        match landing {
            Landing::Checklist => snapshot.phase = Phase::Checklist,
            Landing::Results => snapshot.phase = Phase::Results,
            Landing::Snapshot | Landing::Select(_) | Landing::Prepare(_) => {}
        }
        let same_phase =
            std::mem::discriminant(&snapshot.phase) == std::mem::discriminant(&self.snapshot.phase);
        self.snapshot = snapshot;
        if self.report.as_ref().is_some_and(|(bound, _)| {
            !same_scope
                || !matches!(&self.snapshot.phase, Phase::Report(attempt) if attempt == bound)
        }) {
            self.report = None;
        }
        if !same_scope || !same_phase || !matches!(update, Update::Snapshot) {
            self.pending = false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.rebuild_queue();
        self.sync_results_list(!same_scope || !same_phase);
        if let Landing::Select(index) = landing {
            self.selected = Some(index);
            self.reveal_selection();
        }
        if let Landing::Prepare(index) = landing {
            self.selected = Some(index);
            self.start_selected(cx);
        } else if visible && (!same_phase || matches!(update, Update::Restored)) {
            if matches!(self.snapshot.phase, Phase::Checklist) {
                self.focus_content(window, cx);
            } else if !matches!(self.snapshot.phase, Phase::Report(_)) {
                window.focus(&self.detail_focus, cx);
            }
        }
        cx.notify();
    }

    pub fn open_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_results() {
            self.snapshot.phase = Phase::Results;
            window.focus(&self.detail_focus, cx);
            cx.notify();
        }
    }

    pub fn has_results(&self) -> bool {
        !self.pending
            && matches!(self.snapshot.phase, Phase::Checklist | Phase::Results)
            && self.snapshot.scope.manifest.is_some()
            && self.snapshot.promotion.is_some()
            && self.all_passed
    }

    pub fn refresh_enabled(&self) -> bool {
        !self.pending
            && self.snapshot.can_refresh
            && matches!(
                self.snapshot.phase,
                Phase::Checklist
                    | Phase::Results
                    | Phase::Recovery { .. }
                    | Phase::Guidance(..)
                    | Phase::Decide(_)
                    | Phase::PreparationFailed { .. }
            )
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh_enabled() {
            self.request(Action::Refresh, cx);
        }
    }

    pub fn focus_content(&self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.snapshot.phase, Phase::Checklist) {
            window.focus(&self.list_focus, cx);
        } else {
            window.focus(&self.detail_focus, cx);
        }
    }

    pub fn can_open_target(&self) -> bool {
        !self.pending
            && matches!(
                self.snapshot.phase,
                Phase::Guidance(..)
                    | Phase::Decide(_)
                    | Phase::Preparing(_)
                    | Phase::ManualSetup(_)
            )
    }

    pub fn revision(&self) -> &str {
        &self.snapshot.scope.revision
    }

    pub fn destination(&self) -> &str {
        self.snapshot
            .promotion
            .as_ref()
            .map_or(&self.snapshot.destination, |proof| &proof.destination)
    }

    pub fn can_edit_settings(&self) -> bool {
        !self.pending
            && matches!(
                self.snapshot.phase,
                Phase::Checklist | Phase::Results | Phase::Recovery { .. }
            )
    }

    pub fn save_settings(&mut self, config: QaConfig, cx: &mut Context<Self>) {
        if self.can_edit_settings() {
            self.request(Action::SaveSettings(config), cx);
        }
    }

    pub fn open_target(&mut self, cx: &mut Context<Self>) {
        if let Phase::Guidance(attempt, _)
        | Phase::Decide(attempt)
        | Phase::Preparing(attempt)
        | Phase::ManualSetup(attempt) = &self.snapshot.phase
        {
            self.request(Action::OpenTarget(attempt.clone()), cx);
        }
    }

    pub fn end_session(&mut self, cx: &mut Context<Self>) {
        if self.can_edit_settings() {
            self.request(Action::EndSession, cx);
        }
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.pending || !self.action_has_manifest(&action) {
            return;
        }
        let allowed = match &action {
            Action::Start(key, kind) => {
                matches!(self.snapshot.phase, Phase::Checklist)
                    && self
                        .selected
                        .and_then(|index| self.snapshot.checks.get(index))
                        .is_some_and(|check| {
                            check.key == *key && check.state.start_kind() == Some(*kind)
                        })
            }
            Action::Done(attempt) => {
                matches!(&self.snapshot.phase, Phase::Decide(active) if active == attempt)
            }
            Action::Promote(target) => {
                matches!(self.snapshot.phase, Phase::Results)
                    && self.has_results()
                    && self.snapshot.promotion.as_ref() == Some(target)
            }
            _ => true,
        };
        if !allowed {
            return;
        }
        self.pending = true;
        cx.emit(Request {
            id: Uuid::new_v4(),
            scope: self.snapshot.scope.clone(),
            action,
        });
        cx.notify();
    }

    fn start_selected(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.snapshot.phase, Phase::Checklist) {
            return;
        }
        if let Some(check) = self
            .selected
            .and_then(|index| self.snapshot.checks.get(index))
            && let Some(kind) = check.state.start_kind()
        {
            self.request(Action::Start(check.key.clone(), kind), cx);
        }
    }

    fn action_has_manifest(&self, action: &Action) -> bool {
        !matches!(
            action,
            Action::Start(..) | Action::Done(_) | Action::Promote(_)
        ) || self.snapshot.scope.manifest.is_some()
    }

    #[track_caller]
    fn action_button(
        &self,
        id: &'static str,
        label: &str,
        enabled: bool,
        action: Action,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let generation = self.generation;
        let accessible = match &action {
            Action::Start(_, kind) => kind.label(),
            _ => label,
        }
        .to_owned();
        settings::settings_button(
            id,
            label.into(),
            enabled && !self.pending && self.action_has_manifest(&action),
            false,
            false,
            t,
            cx,
            move |this, _, cx| {
                if this.generation == generation {
                    this.request(action.clone(), cx);
                }
            },
        )
        .aria_label(accessible)
    }

    fn progress(&self, t: Theme) -> impl IntoElement {
        let total = self.snapshot.checks.len();
        let passed = self.passed;
        div()
            .child(if total == 0 {
                "No required checks".into()
            } else {
                format!("{passed} of {total} passed")
            })
            .child(
                div().my(px(8.)).h(px(4.)).bg(t.border_strong).child(
                    div()
                        .h_full()
                        .bg(t.accent)
                        .w(gpui::relative(passed as f32 / total.max(1) as f32)),
                ),
            )
    }

    fn attempt_detail(&self, attempt: &Attempt) -> Div {
        let check = self
            .snapshot
            .checks
            .iter()
            .find(|check| check.key == attempt.check);
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(check.map(|check| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().ui_text(TextRole::Action).child(check.title.clone()))
                    .child(check.instruction.clone())
            }))
    }

    fn sync_results_list(&self, reset: bool) {
        let count = 1 + self.group_progress.len() + self.snapshot.checks.len();
        if reset || self.results_list.item_count() != count {
            self.results_list.reset(count);
        }
    }

    fn results(&self, t: Theme, status: Option<String>) -> AnyElement {
        let ready_base = self.snapshot.ready_base.clone();
        let revision = self.snapshot.scope.revision.clone();
        let destination = self.destination().to_owned();
        let manifest_loaded = self.snapshot.scope.manifest.is_some();
        let outcomes = self.snapshot.ref_outcomes.clone();
        let groups = self.group_progress.clone();
        let checks = self.snapshot.checks.clone();
        div()
            .id("guided-qa-results")
            .track_focus(&self.detail_focus)
            .flex_1()
            .min_h_0()
            .child(
                list(self.results_list.clone(), move |index, _, _| {
                    if index == 0 {
                        return div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children(status.clone())
                            .children(ready_base.as_ref().map(|base| {
                                div()
                                    .child("Reviewed commit range")
                                    .child(div().child(format!("Ready base {base}")))
                                    .child(div().child(format!("Tested revision {revision}")))
                            }))
                            .child(format!("Destination {destination}"))
                            .children(outcomes.iter().cloned().map(|line| div().child(line)))
                            .when(manifest_loaded, |header| {
                                header.child(if checks.is_empty() {
                                    "No manual checks are required for this range"
                                } else {
                                    "Required verification"
                                })
                            })
                            .into_any_element();
                    }
                    if let Some(summary) = groups.get(index - 1) {
                        return div()
                            .ui_text(TextRole::Detail)
                            .text_color(t.text_secondary)
                            .child(summary.clone())
                            .into_any_element();
                    }
                    let Some(check) = checks.get(index - 1 - groups.len()) else {
                        return div().into_any_element();
                    };
                    div()
                        .border_b(hairline())
                        .border_color(t.border_strong)
                        .py(px(8.))
                        .child(check.title.clone())
                        .child(div().child(check.instruction.clone()))
                        .children(
                            check
                                .result_detail
                                .as_deref()
                                .or_else(|| check.state.unresolved_reason())
                                .map(|evidence| {
                                    div()
                                        .text_color(t.text_secondary)
                                        .child(evidence.to_owned())
                                }),
                        )
                        .into_any_element()
                })
                .size_full(),
            )
            .into_any_element()
    }
}

impl Render for GuidedShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::current(cx);
        let action = |id, label, command, cx: &mut Context<Self>| {
            self.action_button(id, label, true, command, t, cx)
        };
        let finish_attempt = |attempt: &Attempt, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(action(
                    "guided-qa-report",
                    "Report issue",
                    Action::ReportIssue(attempt.clone()),
                    cx,
                ))
                .child(action(
                    "guided-qa-later",
                    "Later",
                    Action::Later(attempt.clone()),
                    cx,
                ))
                .child(action(
                    "guided-qa-pause",
                    "Back to checklist",
                    Action::Pause(attempt.clone()),
                    cx,
                ))
        };
        let mut footer = div().flex().flex_wrap().gap(px(8.)).into_any_element();
        let mut detail = div().flex().flex_col().gap(px(10.));
        let title = match &self.snapshot.phase {
            Phase::Loading => "Loading checklist",
            Phase::Checklist => {
                footer = self.checklist_actions(t, cx);
                "Checklist"
            }
            Phase::Preparing(attempt) => {
                detail = detail.child(self.attempt_detail(attempt));
                footer = action(
                    "guided-qa-pause",
                    "Back to checklist",
                    Action::Pause(attempt.clone()),
                    cx,
                )
                .into_any_element();
                "Preparing check"
            }
            Phase::ManualSetup(attempt) => {
                detail = detail
                    .child(self.attempt_detail(attempt))
                    .child("Open the isolated target and verify the build and starting state.");
                footer = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(action(
                        "guided-qa-verify-manual",
                        "Verify manual setup",
                        Action::VerifyManualSetup(attempt.clone()),
                        cx,
                    ))
                    .child(finish_attempt(attempt, cx))
                    .into_any_element();
                "Verify setup"
            }
            Phase::Guidance(attempt, guide) => {
                detail = detail
                    .child(self.attempt_detail(attempt))
                    .child(guide.clone());
                footer = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(action(
                                "guided-qa-review",
                                "Review result",
                                Action::ReviewResult(attempt.clone()),
                                cx,
                            ))
                            .child(action(
                                "guided-qa-guidance",
                                "Show guidance",
                                Action::ShowGuidance(attempt.clone()),
                                cx,
                            )),
                    )
                    .child(finish_attempt(attempt, cx))
                    .into_any_element();
                "Guided check"
            }
            Phase::Decide(attempt) => {
                detail = detail.child(self.attempt_detail(attempt));
                footer = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(action(
                                "guided-qa-done",
                                "Done",
                                Action::Done(attempt.clone()),
                                cx,
                            ))
                            .child(action(
                                "guided-qa-guidance",
                                "Show guidance",
                                Action::ShowGuidance(attempt.clone()),
                                cx,
                            )),
                    )
                    .child(finish_attempt(attempt, cx))
                    .into_any_element();
                "Review result"
            }
            Phase::PreparationFailed {
                attempt,
                reason,
                can_verify_manual_setup,
            } => {
                detail = detail
                    .child(self.attempt_detail(attempt))
                    .child(reason.clone());
                let mut recovery = div().flex().flex_wrap().gap(px(8.)).child(action(
                    "guided-qa-retry",
                    "Retry",
                    Action::Retry(attempt.clone()),
                    cx,
                ));
                if *can_verify_manual_setup {
                    recovery = recovery.child(action(
                        "guided-qa-manual-setup",
                        "Verify manual setup",
                        Action::VerifyManualSetup(attempt.clone()),
                        cx,
                    ));
                }
                footer = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(recovery)
                    .child(finish_attempt(attempt, cx))
                    .into_any_element();
                "Could not prepare check"
            }
            Phase::Report(attempt) => {
                detail = detail.child(self.attempt_detail(attempt));
                if let Some((_, editor)) =
                    self.report.as_ref().filter(|(bound, _)| bound == attempt)
                {
                    detail = detail.child(editor.clone());
                } else {
                    detail = detail.child("Loading report");
                    footer = action(
                        "guided-qa-pause",
                        "Back to checklist",
                        Action::Pause(attempt.clone()),
                        cx,
                    )
                    .into_any_element();
                }
                "Report issue"
            }
            Phase::Undo(attempt) => {
                detail = detail.child(self.attempt_detail(attempt));
                footer = action("guided-qa-undo", "Undo", Action::Undo(attempt.clone()), cx)
                    .into_any_element();
                "Check passed"
            }
            Phase::Results => {
                let mut buttons = div().flex().flex_wrap().gap(px(8.));
                if self.has_results()
                    && let Some(promotion) = &self.snapshot.promotion
                {
                    buttons = buttons.child(action(
                        "guided-qa-promote",
                        "Promote",
                        Action::Promote(promotion.clone()),
                        cx,
                    ));
                }
                buttons = buttons
                    .child(settings::settings_button(
                        "guided-qa-back",
                        "Back to checklist".into(),
                        !self.pending,
                        false,
                        false,
                        t,
                        cx,
                        |this, window, cx| {
                            if !this.pending && matches!(this.snapshot.phase, Phase::Results) {
                                this.snapshot.phase = Phase::Checklist;
                                this.focus_content(window, cx);
                                cx.notify();
                            }
                        },
                    ))
                    .child(action(
                        "guided-qa-return",
                        "Return to work",
                        Action::ReturnToWork,
                        cx,
                    ));
                footer = buttons.into_any_element();
                "QA results"
            }
            Phase::Recovery { reason, retryable } => {
                detail = detail.child(reason.clone());
                let mut buttons = div().flex().flex_wrap().gap(px(8.));
                if *retryable {
                    buttons = buttons.child(action(
                        "guided-qa-retry-recovery",
                        "Retry recovery",
                        Action::RetryRecovery,
                        cx,
                    ));
                }
                footer = buttons
                    .child(action(
                        "guided-qa-return",
                        "Return to work",
                        Action::ReturnToWork,
                        cx,
                    ))
                    .into_any_element();
                "QA needs attention"
            }
            Phase::Promoting(status) => {
                detail = detail.child(status.clone());
                "Verifying promotion"
            }
            Phase::PromotionRecovery {
                operation,
                can_review_again,
                ..
            } => {
                let mut buttons = div().flex().flex_wrap().gap(px(8.)).child(action(
                    "guided-qa-retry-promotion",
                    "Retry promotion",
                    Action::RetryPromotion(*operation),
                    cx,
                ));
                if *can_review_again {
                    buttons = buttons.child(action(
                        "guided-qa-review-promotion-again",
                        "Refresh for fresh review",
                        Action::ReviewPromotionAgain(*operation),
                        cx,
                    ));
                }
                footer = buttons
                    .child(action(
                        "guided-qa-return",
                        "Return to work",
                        Action::ReturnToWork,
                        cx,
                    ))
                    .into_any_element();
                "Promotion needs attention"
            }
            Phase::Verified {
                newer_commits,
                cleanup_pending,
                ..
            } => {
                let mut buttons = div().flex().flex_wrap().gap(px(8.));
                if *cleanup_pending {
                    buttons = buttons.child(action(
                        "guided-qa-cleanup",
                        "Retry cleanup",
                        Action::RetryCleanup,
                        cx,
                    ));
                }
                if *newer_commits {
                    buttons = buttons.child(action(
                        "guided-qa-next",
                        "Review next batch",
                        Action::NextBatch,
                        cx,
                    ));
                }
                footer = buttons
                    .child(action(
                        "guided-qa-return",
                        "Return to work",
                        Action::ReturnToWork,
                        cx,
                    ))
                    .into_any_element();
                "Promotion verified"
            }
        };
        let body = match &self.snapshot.phase {
            Phase::Checklist => self.checklist(t, cx),
            Phase::Results => self.results(t, None),
            Phase::PromotionRecovery {
                reason,
                can_review_again,
                ..
            } => {
                let status = if *can_review_again {
                    reason.clone()
                } else {
                    format!(
                        "{reason}\nA ref may already have advanced. Retry checks the original delivery. If a ref or destination has moved, inspect the recorded outcomes before resolving it in Git."
                    )
                };
                self.results(t, Some(status))
            }
            Phase::Verified { receipt, .. } => self.results(t, Some(receipt.clone())),
            _ => div()
                .id("guided-qa-detail")
                .track_focus(&self.detail_focus)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(detail)
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(18.))
            .py(px(12.))
            .gap(px(8.))
            .child(div().ui_text(TextRole::Header).child(title))
            .when(
                !matches!(self.snapshot.phase, Phase::Loading | Phase::Recovery { .. }),
                |root| root.child(self.progress(t)),
            )
            .children(self.snapshot.notice.clone())
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct ReviewWindow(Entity<GuidedShell>);

    impl Render for ReviewWindow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("guided-qa-test")
                .size_full()
                .flex()
                .flex_col()
                .on_key_down(navigate_tab)
                .child(self.0.clone())
        }
    }

    #[gpui::test]
    fn keyboard_returns_to_the_checklist_and_uses_the_current_check_action(
        cx: &mut gpui::TestAppContext,
    ) {
        let check = CheckKey {
            id: "pin-atlas".into(),
            version: 1,
        };
        let attempt = Attempt {
            id: Uuid::new_v4(),
            check: check.clone(),
        };
        let snapshot = |phase, kind| Snapshot {
            scope: ReviewScope {
                session: Uuid::nil(),
                revision: "reviewed".into(),
                manifest: Some("checklist".into()),
            },
            checks: vec![Check {
                key: check.clone(),
                group: "Projects".into(),
                title: "Pin Atlas".into(),
                instruction: "Pin Atlas to move it to the top".into(),
                has_report: false,
                has_draft: false,
                state: CheckState::Runnable(kind),
                result_detail: None,
            }]
            .into(),
            phase,
            notice: None,
            destination: "ready".into(),
            promotion: None,
            ready_base: None,
            ref_outcomes: Vec::new(),
            can_refresh: false,
        };
        let requests = Rc::new(RefCell::new(Vec::<Action>::new()));
        let captured = requests.clone();
        let (window_view, cx) = cx.add_window_view(|window, cx| {
            let shell =
                cx.new(|cx| GuidedShell::new(snapshot(Phase::Checklist, StartKind::Start), cx));
            cx.subscribe(&shell, move |_, _, request: &Request, _| {
                captured.borrow_mut().push(request.action.clone());
            })
            .detach();
            shell.update(cx, |shell, cx| shell.focus_content(window, cx));
            ReviewWindow(shell)
        });
        let shell = cx.read(|app| window_view.read(app).0.clone());

        cx.simulate_keystrokes("enter");
        assert!(requests.borrow().is_empty());
        cx.simulate_keystrokes("down enter");
        assert!(matches!(
            requests.borrow_mut().pop(),
            Some(Action::Start(key, StartKind::Start)) if key == check
        ));

        for kind in [StartKind::Resume, StartKind::Restart] {
            cx.update(|window, app| {
                shell.update(app, |shell, cx| {
                    shell.update_review(
                        snapshot(Phase::Decide(attempt.clone()), kind),
                        Update::Settled,
                        true,
                        window,
                        cx,
                    );
                });
            });
            cx.simulate_keystrokes("tab tab tab tab tab enter");
            assert!(matches!(
                requests.borrow_mut().pop(),
                Some(Action::Pause(active)) if active == attempt
            ));
            cx.update(|window, app| {
                shell.update(app, |shell, cx| {
                    shell.update_review(
                        snapshot(Phase::Checklist, kind),
                        Update::Settled,
                        true,
                        window,
                        cx,
                    );
                });
            });
            cx.simulate_keystrokes("enter");
            assert!(matches!(
                requests.borrow_mut().pop(),
                Some(Action::Start(key, requested)) if key == check && requested == kind
            ));
        }
    }
}
