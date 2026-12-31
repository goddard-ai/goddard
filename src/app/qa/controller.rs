//! Connects the QA window to the daemon's review and operation receipts.
use super::{
    guided_shell::{Action, GuidedShell, Request},
    reviewer_flow as ui, *,
};
use crate::app::qa_report::{ReportPane, ReportPaneEvent, request_reports};
use anyhow::Context as _;
use review::{GuidedQaAction as Rpc, GuidedQaView, ReviewAction, ReviewBlocker};
use waku_protocol::{
    Command, ResponsePayload, guided_qa as review,
    qa_reports::{QaReport, QaReportAction, QaReportDelivery, QaReportObservation},
};

#[derive(Default)]
pub(super) struct Controller {
    view: Option<GuidedQaView>,
    busy: bool,
    report: Option<(ui::Attempt, Entity<ReportPane>)>,
    last_opened_attempt: Option<Uuid>,
    drafts: HashMap<String, Uuid>,
    queued_request: Option<Request>,
    preparing: Option<review::CheckKey>,
    last_poll: Option<std::time::Instant>,
}

fn request_review(
    client: &waku_client::DaemonClient,
    record: review::ReviewCheckout,
    action: Rpc,
) -> anyhow::Result<GuidedQaView> {
    let response = client.request(
        Uuid::nil(),
        Uuid::nil(),
        Command::GuidedQa { record, action },
    )?;
    match response {
        ResponsePayload::GuidedQa { view } => Ok(*view),
        _ => anyhow::bail!("The daemon does not support Guided QA"),
    }
}

impl Waku {
    pub(super) fn mount_guided_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(qa) = &self.qa_window else { return };
        let shell =
            cx.new(|cx| GuidedShell::new(empty_snapshot(&qa.record, ui::Phase::Loading), cx));
        cx.subscribe_in(&shell, window, |this, _, request: &Request, window, cx| {
            this.act_on_guided_review(request, window, cx);
        })
        .detach();
        self.qa_window.as_mut().unwrap().guided = Some(shell);
        let update = if self.qa_window.as_ref().is_some_and(|qa| qa.restored) {
            ui::Update::Restored
        } else {
            ui::Update::Settled
        };
        self.run_guided_review(Rpc::Open, update, window, cx);
        let handle = window
            .window_handle()
            .downcast::<Waku>()
            .expect("QA window root");
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                if handle
                    .update(cx, |this, window, cx| {
                        if let Some(qa) = &this.qa_window
                            && !qa.controller.busy
                            && !qa.completed
                            && qa.controller.report.is_none()
                            && qa.controller.view.as_ref().is_some_and(|view| {
                                view.snapshot.attempt.as_ref().is_some_and(|attempt| {
                                    attempt.phase != review::AttemptPhase::Paused
                                }) || view.snapshot.report_delivery.is_some()
                                    || view
                                        .snapshot
                                        .promotion_blockers
                                        .contains(&ReviewBlocker::UndoPending)
                                    || qa
                                        .controller
                                        .last_poll
                                        .is_none_or(|last| last.elapsed() >= Duration::from_secs(3))
                            })
                        {
                            this.run_guided_review(Rpc::Poll, ui::Update::Snapshot, window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn guided_target_log(&self) -> Option<&std::path::Path> {
        self.qa_window
            .as_ref()?
            .controller
            .view
            .as_ref()?
            .log_path
            .as_deref()
    }

    pub(super) fn guided_dev_status(&self) -> Option<&'static str> {
        let view = self.qa_window.as_ref()?.controller.view.as_ref()?;
        Some(if view.log_path.is_some() {
            if view
                .snapshot
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.phase == review::AttemptPhase::Preparing)
            {
                "Preparing target"
            } else {
                "Managed target running"
            }
        } else if preparation_failure(&view.snapshot, None).is_some() {
            "Setup failed"
        } else {
            "Stopped"
        })
    }

    fn run_guided_review(
        &mut self,
        action: Rpc,
        update: ui::Update,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = self.qa_window.as_mut() else {
            return;
        };
        if qa.controller.busy {
            return;
        }
        qa.controller.busy = true;
        qa.controller.last_poll = Some(std::time::Instant::now());
        let record = qa.record.clone();
        let client = self.daemon.client();
        let handle = window
            .window_handle()
            .downcast::<Waku>()
            .expect("QA window root");
        let closing = matches!(action, Rpc::Close);
        let report_attempt = match &action {
            Rpc::Report { attempt } => Some(attempt.clone()),
            _ => None,
        };
        let reporting = report_attempt.is_some();
        let opening = matches!(
            action,
            Rpc::Open | Rpc::Refresh | Rpc::ReviewPromotionAgain { .. }
        );
        if matches!(action, Rpc::Promote { .. } | Rpc::RetryPromotion { .. }) {
            let mut snapshot = qa
                .controller
                .view
                .as_ref()
                .map_or_else(|| empty_snapshot(&qa.record, ui::Phase::Loading), present);
            snapshot.phase =
                ui::Phase::Promoting(format!("Delivering {}", snapshot.scope.revision));
            snapshot.promotion = None;
            if let Some(shell) = &qa.guided {
                shell.update(cx, |shell, cx| {
                    shell.update_review(snapshot, ui::Update::Settled, true, window, cx)
                });
            }
        }
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = record.project_id;
                    let reviewer = record.project_id;
                    let view = request_review(&client, record, action)?;
                    let reports = if reporting || view.snapshot.report_delivery.is_some() || opening
                    {
                        request_reports(&client, project, reviewer, QaReportAction::List)?
                    } else {
                        Vec::new()
                    };
                    Ok::<_, anyhow::Error>((view, reports))
                })
                .await;
            let _ = handle.update(cx, |this, window, cx| {
                let Some(qa) = this.qa_window.as_mut() else {
                    return;
                };
                qa.controller.busy = false;
                let queued = qa.controller.queued_request.take();
                match result {
                    Ok((view, reports)) => {
                        if opening || reporting {
                            qa.controller.drafts = reports
                                .iter()
                                .filter(|report| report.delivery == QaReportDelivery::Draft)
                                .map(|report| (report.observation.check_id.clone(), report.id))
                                .collect();
                        }
                        let editor = if reporting {
                            report_attempt
                                .as_ref()
                                .and_then(|attempt| report_for_attempt(&view, &reports, attempt))
                        } else {
                            view.snapshot.report_delivery.as_ref().and_then(|delivery| {
                                reports
                                    .iter()
                                    .find(|report| report.id == delivery.report_id)
                                    .cloned()
                            })
                        };
                        if closing || view.ended {
                            if let Some(problem) = &view.problem {
                                this.show_toast(problem.clone());
                            }
                            this.finish_guided_window(view.ended, false, window, cx);
                            return;
                        }
                        let close_after =
                            view.delivery.as_ref().is_some_and(|delivery| {
                                delivery.verified && !delivery.cleanup_pending
                            }) && view.newer_commit_count == Some(0);
                        this.publish_guided_review(view, update, editor, window, cx);
                        if close_after {
                            this.finish_guided_window(true, false, window, cx);
                        }
                    }
                    Err(error) => {
                        let reason = format!("{error:#}");
                        // A failed request can have committed. Never republish
                        // an old verdict or promotion affordance from that reply.
                        let snapshot = empty_snapshot(
                            &qa.record,
                            ui::Phase::Recovery {
                                reason,
                                retryable: true,
                            },
                        );
                        if let Some(shell) = &qa.guided {
                            shell.update(cx, |shell, cx| {
                                shell.update_review(snapshot, ui::Update::Settled, true, window, cx)
                            });
                        }
                    }
                }
                if let Some(request) = queued {
                    this.act_on_guided_review(&request, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn publish_guided_review(
        &mut self,
        view: GuidedQaView,
        update: ui::Update,
        editor: Option<QaReport>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(update, ui::Update::Snapshot)
            && editor.is_none()
            && let Some(qa) = &mut self.qa_window
            && let Some(old) = &qa.controller.view
            && old.snapshot.generation == view.snapshot.generation
            && old.manual_ready == view.manual_ready
            && old.target_url == view.target_url
            && old.problem == view.problem
            && old.promotion_proof == view.promotion_proof
            && old.delivery == view.delivery
            && old.newer_commit_count == view.newer_commit_count
        {
            qa.controller.view = Some(view);
            return;
        }
        let mut snapshot = present(&view);
        if let Some(log) = &view.log_path
            && matches!(
                snapshot.phase,
                ui::Phase::Preparing(_) | ui::Phase::ManualSetup(_)
            )
        {
            snapshot.notice = Some(format!("Target log at {}", log.display()));
        }
        let (shell, visible, report) = {
            let qa = self.qa_window.as_mut().expect("QA window");
            let previous = qa.controller.view.as_ref();
            for check in std::rc::Rc::make_mut(&mut snapshot.checks) {
                check.has_draft = qa.controller.drafts.contains_key(&check.key.id);
            }
            if let Some(key) = &qa.controller.preparing
                && let Some((attempt, reason)) = preparation_failure(&view.snapshot, Some(key))
                && !matches!(update, ui::Update::Restored)
            {
                snapshot.phase = ui::Phase::PreparationFailed {
                    attempt: ui_attempt(attempt),
                    reason: reason.clone(),
                    can_verify_manual_setup: false,
                };
            }
            let update = match (update, previous.and_then(provisional), provisional(&view)) {
                (ui::Update::Snapshot, Some(attempt), None) => {
                    ui::Update::DoneFinalized(attempt.attempt_id)
                }
                (update, _, _) => update,
            };
            if !qa.restored
                && previous.is_none()
                && view.snapshot.checks.is_empty()
                && view.promotion_proof.is_some()
            {
                snapshot.phase = ui::Phase::Results;
            }
            if previous.is_some_and(|old| old.delivery.as_ref().is_some_and(|d| !d.verified))
                && view.delivery.is_none()
                && view.promotion_proof.is_some()
            {
                snapshot.phase = ui::Phase::Results;
            }
            if let Some(active) = &view.snapshot.attempt
                && let Some(url) = &view.target_url
                && qa.controller.last_opened_attempt != Some(active.key.attempt_id)
            {
                qa.controller.last_opened_attempt = Some(active.key.attempt_id);
                cx.open_url(url);
            }
            let changed_checkout = qa.record.checkout.commit.sha != view.checkout.commit.sha
                || qa.record.checkout.worktree.path != view.checkout.worktree.path;
            qa.record.checkout = view.checkout.clone();
            let id = qa.record.session_id;
            let progress = (
                snapshot
                    .checks
                    .iter()
                    .filter(|check| {
                        matches!(
                            check.state,
                            ui::CheckState::Passed | ui::CheckState::ProvisionalPass
                        )
                    })
                    .count(),
                snapshot.checks.len(),
            );
            let available = snapshot.promotion.is_some();
            let _ = qa.parent.update(cx, |parent, cx| {
                parent.qa_progress.insert(id, progress);
                if available {
                    parent.qa_results_available.insert(id);
                } else {
                    parent.qa_results_available.remove(&id);
                }
                if changed_checkout {
                    parent.state.qa_sessions.insert(id, qa.record.clone());
                    parent.save();
                }
                cx.notify();
            });
            qa.completed = view
                .delivery
                .as_ref()
                .is_some_and(|delivery| delivery.verified);
            qa.status = view
                .log_path
                .as_ref()
                .map(|path| format!("Target log at {}", path.display()));
            qa.batch.distance = view.newer_commit_count.unwrap_or_default();
            if editor.is_none() {
                qa.controller.report = None;
            }
            qa.controller.view = Some(view);
            let shell = qa.guided.clone().expect("Guided QA shell");
            let visible = self.qa_setup.is_none()
                && !self
                    .qa_window
                    .as_ref()
                    .is_some_and(|qa| qa.batch.is_terminal());
            (shell, visible, (editor, update))
        };
        let (editor, update) = report;
        if let Some(report) = editor {
            let attempt = report_attempt(&report);
            snapshot.phase = ui::Phase::Report(attempt.clone());
            self.mount_report(attempt, report, window, cx);
        }
        shell.update(cx, |shell, cx| {
            shell.update_review(snapshot, update, visible, window, cx);
        });
    }

    fn act_on_guided_review(
        &mut self,
        request: &Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = &mut self.qa_window else {
            return;
        };
        if qa.controller.busy {
            qa.controller.queued_request = Some(request.clone());
            return;
        }
        let mut update = ui::Update::Settled;
        let view = qa.controller.view.as_ref();
        let action = match &request.action {
            Action::ReturnToWork => {
                self.request_window_close(window, cx);
                return;
            }
            Action::RetryRecovery => Rpc::Open,
            Action::Refresh => Rpc::Refresh,
            Action::RetryPromotion(operation) => Rpc::RetryPromotion {
                operation: *operation,
            },
            Action::ReviewPromotionAgain(operation) => Rpc::ReviewPromotionAgain {
                operation: *operation,
            },
            Action::RetryCleanup => {
                let Some(delivery) = view.and_then(|view| view.delivery.as_ref()) else {
                    return;
                };
                Rpc::RetryCleanup {
                    operation: delivery.operation,
                }
            }
            Action::NextBatch
                if qa.completed
                    && view
                        .and_then(|v| v.delivery.as_ref())
                        .is_some_and(|d| !d.cleanup_pending) =>
            {
                self.finish_guided_window(true, true, window, cx);
                return;
            }
            Action::SaveSettings(config) => {
                self.store_guided_settings(config.clone(), cx);
                Rpc::Open
            }
            Action::EndSession => {
                self.confirm_guided_action(Rpc::End, "End QA session?", "The isolated checkout will be removed if it is clean. Saved review history and reports remain.", "End session", window, cx);
                return;
            }
            _ => {
                let Some(view) = view else { return };
                let snapshot = &view.snapshot;
                if request.scope != scope(snapshot) {
                    return;
                }
                let attempt_by_id = |attempt: &ui::Attempt| attempt_key(snapshot, attempt);
                let action = match &request.action {
                    Action::Start(check, kind) => {
                        let key = wire_key(check);
                        match kind {
                            ui::StartKind::Start => {
                                qa.controller.preparing = Some(key.clone());
                                ReviewAction::Start {
                                    check: key,
                                    target_id: Uuid::new_v4(),
                                }
                            }
                            ui::StartKind::Resume | ui::StartKind::Restart => {
                                let Some(attempt) = snapshot.attempt.as_ref().filter(|attempt| {
                                    attempt.key.check == key
                                        && attempt.phase == AttemptPhase::Paused
                                }) else {
                                    return;
                                };
                                if *kind == ui::StartKind::Resume {
                                    ReviewAction::Resume {
                                        attempt: attempt.key.clone(),
                                    }
                                } else {
                                    qa.controller.preparing = Some(key);
                                    ReviewAction::Restart {
                                        attempt: attempt.key.clone(),
                                        target_id: Uuid::new_v4(),
                                    }
                                }
                            }
                        }
                    }
                    Action::Reopen(check) => ReviewAction::MakeReady {
                        check: wire_key(check),
                    },
                    Action::Retest(check) => ReviewAction::Retest {
                        check: wire_key(check),
                    },
                    Action::ReviewResult(attempt) => ReviewAction::Decide {
                        attempt: attempt_by_id(attempt),
                    },
                    Action::Done(attempt) => ReviewAction::Done {
                        attempt: attempt_by_id(attempt),
                    },
                    Action::Undo(attempt) => ReviewAction::Undo {
                        attempt: attempt_by_id(attempt),
                    },
                    Action::Pause(attempt) => {
                        qa.controller.preparing = None;
                        if snapshot.attempt.is_none() {
                            self.republish_guided_review(window, cx);
                            return;
                        }
                        ReviewAction::Pause {
                            attempt: attempt_by_id(attempt),
                        }
                    }
                    Action::Retry(attempt) => ReviewAction::MakeReady {
                        check: wire_key(&attempt.check),
                    },
                    Action::Later(attempt) => {
                        qa.controller.preparing = None;
                        update = ui::Update::Deferred;
                        ReviewAction::Later {
                            check: wire_key(&attempt.check),
                            reason: None,
                        }
                    }
                    Action::OpenTarget(attempt) => {
                        if let Some(url) = &view.target_url
                            && snapshot
                                .attempt
                                .as_ref()
                                .is_some_and(|current| current.key == attempt_by_id(attempt))
                        {
                            cx.open_url(url);
                        }
                        self.republish_guided_review(window, cx);
                        return;
                    }
                    Action::VerifyManualSetup(attempt) => {
                        let attempt = attempt_by_id(attempt);
                        let revision = snapshot.candidate.revision.candidate_sha.clone();
                        let detail = format!(
                            "Confirm you can see the required state in the isolated target and its build reports revision {revision}."
                        );
                        self.confirm_guided_action(
                            Rpc::VerifyManual { attempt, revision },
                            "Verify manual setup",
                            &detail,
                            "Verify setup",
                            window,
                            cx,
                        );
                        return;
                    }
                    Action::Promote(promotion) => {
                        self.run_guided_review(
                            Rpc::Promote {
                                operation: request.id,
                                proof: promotion.proof.clone(),
                            },
                            update,
                            window,
                            cx,
                        );
                        return;
                    }
                    Action::ShowGuidance(attempt) => {
                        let attempt = attempt_by_id(attempt);
                        self.run_guided_review(Rpc::ShowGuidance { attempt }, update, window, cx);
                        return;
                    }
                    Action::ReportIssue(attempt) => {
                        let attempt = attempt_by_id(attempt);
                        self.run_guided_review(Rpc::Report { attempt }, update, window, cx);
                        return;
                    }
                    Action::ViewReport(check) => {
                        self.open_linked_report(check, window, cx);
                        return;
                    }
                    _ => {
                        self.republish_guided_review(window, cx);
                        return;
                    }
                };
                Rpc::Apply(review::ReviewRequest {
                    session_id: snapshot.identity.session_id,
                    candidate_id: snapshot.candidate.id,
                    generation: snapshot.generation,
                    operation_id: request.id,
                    action,
                })
            }
        };
        self.run_guided_review(action, update, window, cx);
    }

    fn confirm_guided_action(
        &mut self,
        action: Rpc,
        title: &str,
        description: &str,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            title,
            Some(description),
            &[
                gpui::PromptButton::cancel("Cancel"),
                gpui::PromptButton::ok(label.to_owned()),
            ],
            cx,
        );
        let handle = window
            .window_handle()
            .downcast::<Waku>()
            .expect("QA window root");
        cx.spawn(async move |_, cx| {
            let confirmed = answer.await.ok().map(prompt_answer_index) == Some(1);
            let _ = handle.update(cx, |this, window, cx| {
                if confirmed {
                    this.run_guided_review(action, ui::Update::Settled, window, cx);
                } else {
                    this.republish_guided_review(window, cx);
                }
            });
        })
        .detach();
    }

    fn republish_guided_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self
            .qa_window
            .as_ref()
            .and_then(|qa| qa.controller.view.clone())
        {
            self.publish_guided_review(view, ui::Update::Settled, None, window, cx);
        }
    }

    fn store_guided_settings(&mut self, config: QaConfig, cx: &mut Context<Self>) {
        let Some(qa) = &mut self.qa_window else {
            return;
        };
        qa.record.config = config;
        let record = qa.record.clone();
        let _ = qa.parent.update(cx, |parent, _| {
            parent
                .state
                .qa_configs
                .insert(record.project_id, record.config.clone());
            parent.state.qa_sessions.insert(record.session_id, record);
            parent.save();
        });
    }

    fn mount_report(
        &mut self,
        attempt: ui::Attempt,
        report: QaReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = self.qa_window.as_mut() else {
            return;
        };
        let reviewer = qa.record.project_id;
        let daemon = self.daemon.clone();
        let dispatch = qa.controller.view.as_ref().is_some_and(|view| {
            view.snapshot.attempt.as_ref().is_some_and(|active| {
                active.key.attempt_id == attempt.id && active.phase == review::AttemptPhase::Decide
            }) || preparation_failure(&view.snapshot, Some(&wire_key(&attempt.check)))
                .is_some_and(|(key, _)| key.attempt_id == attempt.id)
                || view
                    .snapshot
                    .report_delivery
                    .as_ref()
                    .is_some_and(|delivery| delivery.report_id == report.id)
        });
        let pane = cx.new(|cx| ReportPane::new(daemon, reviewer, report, dispatch, window, cx));
        cx.subscribe_in(
            &pane,
            window,
            |this, _, event: &ReportPaneEvent, window, cx| {
                let Some(qa) = &mut this.qa_window else {
                    return;
                };
                let Some((attempt, _)) = qa.controller.report.clone() else {
                    return;
                };
                match event {
                    ReportPaneEvent::Updated(report)
                        if matches!(report.delivery, QaReportDelivery::Recorded { .. }) =>
                    {
                        qa.controller.drafts.remove(&report.observation.check_id);
                        this.run_guided_review(
                            Rpc::Poll,
                            ui::Update::ReportLinked(attempt.id),
                            window,
                            cx,
                        );
                    }
                    ReportPaneEvent::Updated(report)
                        if report.delivery == QaReportDelivery::Draft =>
                    {
                        qa.controller
                            .drafts
                            .insert(report.observation.check_id.clone(), report.id);
                    }
                    ReportPaneEvent::Back | ReportPaneEvent::Discarded(_) => {
                        if let ReportPaneEvent::Discarded(id) = event {
                            qa.controller.drafts.retain(|_, saved| saved != id);
                        }
                        let request = qa.controller.view.as_ref().and_then(|view| {
                            view.snapshot
                                .attempt
                                .as_ref()
                                .filter(|active| active.key.attempt_id == attempt.id)
                                .map(|active| review::ReviewRequest {
                                    session_id: view.snapshot.identity.session_id,
                                    candidate_id: view.snapshot.candidate.id,
                                    generation: view.snapshot.generation,
                                    operation_id: Uuid::new_v4(),
                                    action: ReviewAction::LeaveCheck {
                                        attempt: active.key.clone(),
                                    },
                                })
                        });
                        if let Some(request) = request {
                            this.run_guided_review(
                                Rpc::Apply(request),
                                ui::Update::Settled,
                                window,
                                cx,
                            );
                        } else {
                            this.republish_guided_review(window, cx);
                        }
                    }
                    ReportPaneEvent::OpenBossMessage(message) => {
                        let _ = qa.parent.update(cx, |parent, cx| {
                            if let Some(session) = parent
                                .state
                                .sessions
                                .iter()
                                .find(|session| parent.boss_chat_key_for(session).is_some())
                                .map(|session| session.id)
                            {
                                parent.select_session(session, cx);
                                parent.scroll_to_navigation_turn(*message, cx);
                            }
                            let _ = parent
                                .window_handle
                                .update(cx, |_, window, _| window.activate_window());
                        });
                    }
                    _ => {}
                }
            },
        )
        .detach();
        if let Some(shell) = &qa.guided {
            shell.update(cx, |shell, cx| {
                shell.set_report(attempt.clone(), pane.clone().into(), cx)
            });
        }
        qa.controller.report = Some((attempt, pane));
    }

    fn open_linked_report(
        &mut self,
        check: &ui::CheckKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = &mut self.qa_window else {
            return;
        };
        let Some(view) = qa.controller.view.clone() else {
            return;
        };
        let id = qa.controller.drafts.get(&check.id).copied().or_else(|| {
            view.snapshot
                .reports
                .iter()
                .rev()
                .find(|report| report.attempt.check.id == check.id)
                .map(|report| report.report_id)
        });
        let Some(id) = id else {
            self.republish_guided_review(window, cx);
            return;
        };
        let reviewer = qa.record.project_id;
        let project = qa.record.project_id;
        let client = self.daemon.client();
        let handle = window
            .window_handle()
            .downcast::<Waku>()
            .expect("QA window root");
        qa.controller.busy = true;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    request_reports(&client, project, reviewer, QaReportAction::List)?
                        .into_iter()
                        .find(|report| report.id == id)
                        .context("The linked QA report is unavailable")
                })
                .await;
            let _ = handle.update(cx, |this, window, cx| {
                if let Some(qa) = &mut this.qa_window {
                    qa.controller.busy = false;
                }
                match result {
                    Ok(report) => this.publish_guided_review(
                        view,
                        ui::Update::Settled,
                        Some(report),
                        window,
                        cx,
                    ),
                    Err(error) => {
                        this.show_toast(error.to_string());
                        this.republish_guided_review(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn close_guided_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = &self.qa_window else { return };
        if qa.controller.busy
            || qa
                .controller
                .report
                .as_ref()
                .is_some_and(|(_, pane)| !pane.read(cx).can_leave(cx))
        {
            self.show_toast("Wait for the QA update or save the report draft before closing.");
            return;
        }
        if qa.controller.view.is_none() || qa.completed {
            self.finish_guided_window(false, false, window, cx);
        } else {
            self.run_guided_review(Rpc::Close, ui::Update::Settled, window, cx);
        }
    }

    fn finish_guided_window(
        &mut self,
        forget: bool,
        next: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(qa) = &self.qa_window else { return };
        let verified = qa.completed;
        let id = qa.record.session_id;
        let project = qa.record.project_id;
        let _ = qa.parent.update(cx, |parent, cx| {
            parent.qa_windows.remove(&id);
            if forget {
                parent.forget_qa_checkout(id);
            } else {
                parent.qa_progress.remove(&id);
                parent.qa_results_available.remove(&id);
            }
            if verified {
                parent.show_toast("Promotion verified");
            }
            if next && let Some(config) = parent.state.qa_configs.get(&project).cloned() {
                parent.prepare_qa(project, config, cx);
            }
            let _ = parent
                .window_handle
                .update(cx, |_, window, _| window.activate_window());
            cx.notify();
        });
        window.remove_window();
    }
}

fn provisional(view: &GuidedQaView) -> Option<&review::AttemptKey> {
    view.snapshot
        .checks
        .iter()
        .find_map(|check| match &check.status {
            review::CheckStatus::ProvisionalPass { attempt, .. } => Some(attempt),
            _ => None,
        })
}

fn scope(snapshot: &review::ReviewSnapshot) -> ui::ReviewScope {
    ui::ReviewScope {
        session: snapshot.identity.session_id,
        revision: snapshot.candidate.revision.candidate_sha.clone(),
        manifest: Some(snapshot.candidate.manifest_fingerprint.clone()),
    }
}

fn empty_snapshot(record: &QaSessionRecord, phase: ui::Phase) -> ui::Snapshot {
    ui::Snapshot {
        scope: ui::ReviewScope {
            session: record.session_id,
            revision: record.checkout.commit.sha.clone(),
            manifest: None,
        },
        checks: Default::default(),
        phase,
        notice: None,
        destination: record.config.ready_branch.clone(),
        promotion: None,
        ready_base: None,
        ref_outcomes: Vec::new(),
        can_refresh: true,
    }
}

fn wire_key(check: &ui::CheckKey) -> review::CheckKey {
    review::CheckKey {
        id: check.id.clone(),
        version: check.version,
    }
}

fn ui_attempt(key: &review::AttemptKey) -> ui::Attempt {
    ui::Attempt {
        id: key.attempt_id,
        check: ui::CheckKey {
            id: key.check.id.clone(),
            version: key.check.version,
        },
    }
}

fn attempt_key(snapshot: &review::ReviewSnapshot, attempt: &ui::Attempt) -> review::AttemptKey {
    review::AttemptKey {
        session_id: snapshot.identity.session_id,
        candidate_id: snapshot.candidate.id,
        attempt_id: attempt.id,
        check: wire_key(&attempt.check),
    }
}

fn report_attempt(report: &QaReport) -> ui::Attempt {
    let source = &report.observation;
    ui::Attempt {
        id: source.attempt_id,
        check: ui::CheckKey {
            id: source.check_id.clone(),
            version: source.check_version,
        },
    }
}

fn report_for_attempt(
    view: &GuidedQaView,
    reports: &[QaReport],
    key: &review::AttemptKey,
) -> Option<QaReport> {
    let snapshot = &view.snapshot;
    if let Some(report) = reports
        .iter()
        .find(|report| report.observation.attempt_id == key.attempt_id)
    {
        return Some(report.clone());
    }
    let definition = &snapshot
        .checks
        .iter()
        .find(|check| check.definition.key == key.check)?
        .definition;
    Some(QaReport::draft(
        snapshot.identity.project_id,
        QaReportObservation {
            session_id: key.session_id,
            candidate_id: key.candidate_id,
            attempt_id: key.attempt_id,
            check_id: key.check.id.clone(),
            check_version: key.check.version,
            check_title: definition.title.clone(),
            observed_sha: snapshot.candidate.revision.candidate_sha.clone(),
            scenario: match &definition.setup {
                review::CheckSetup::Manual => None,
                review::CheckSetup::Scenario { name, .. } => Some(name.clone()),
            },
            follows_report: snapshot
                .reports
                .iter()
                .rev()
                .find(|report| report.attempt.check.id == key.check.id)
                .map(|report| report.report_id),
        },
    ))
}

fn preparation_failure<'a>(
    snapshot: &'a review::ReviewSnapshot,
    key: Option<&review::CheckKey>,
) -> Option<(&'a review::AttemptKey, &'a String)> {
    snapshot
        .checks
        .iter()
        .find_map(|check| match &check.status {
            review::CheckStatus::SetupBlocked { attempt, reason }
                if key.is_none_or(|key| key == &attempt.check) =>
            {
                Some((attempt, reason))
            }
            _ => None,
        })
}

fn present(view: &GuidedQaView) -> ui::Snapshot {
    use review::{AttemptPhase, CheckStatus, Destination};
    let snapshot = &view.snapshot;
    let revision = &snapshot.candidate.revision;
    let destination = match revision.destination {
        Destination::Local => format!("Local {}", revision.ready_branch),
        Destination::Origin { .. } => format!(
            "origin/{} and local {}",
            revision.ready_branch, revision.ready_branch
        ),
    };
    let phase = if let Some(delivery) = &view.delivery {
        if delivery.verified {
            ui::Phase::Verified {
                receipt: format!(
                    "Promotion verified · {} · {destination}{}",
                    revision.candidate_sha,
                    delivery
                        .problem
                        .as_ref()
                        .map_or_else(String::new, |error| format!(
                            "\nCleanup needs attention. {error}"
                        ))
                ),
                newer_commits: view.newer_commits && !delivery.cleanup_pending,
                cleanup_pending: delivery.cleanup_pending,
            }
        } else {
            ui::Phase::PromotionRecovery {
                operation: delivery.operation,
                reason: delivery
                    .problem
                    .clone()
                    .unwrap_or_else(|| "Check the recorded delivery before retrying.".into()),
                can_review_again: delivery.can_review_again,
            }
        }
    } else if snapshot
        .promotion_blockers
        .contains(&ReviewBlocker::VerifyCheckout)
    {
        ui::Phase::Recovery {
            reason: view
                .problem
                .clone()
                .unwrap_or_else(|| "Verify the saved checkout before continuing.".into()),
            retryable: true,
        }
    } else if let Some(attempt) = provisional(view) {
        ui::Phase::Undo(ui_attempt(attempt))
    } else if let Some(attempt) = &snapshot.attempt {
        let key = ui_attempt(&attempt.key);
        match attempt.phase {
            AttemptPhase::Preparing if view.manual_ready => ui::Phase::ManualSetup(key),
            AttemptPhase::Preparing => ui::Phase::Preparing(key),
            AttemptPhase::Guided => {
                ui::Phase::Guidance(key, view.instruction.clone().unwrap_or_default())
            }
            AttemptPhase::Decide => ui::Phase::Decide(key),
            AttemptPhase::Paused => ui::Phase::Checklist,
        }
    } else {
        ui::Phase::Checklist
    };
    let paused = snapshot
        .attempt
        .as_ref()
        .filter(|attempt| attempt.phase == AttemptPhase::Paused);
    ui::Snapshot {
        scope: scope(snapshot),
        checks: snapshot.checks.iter().map(|check| {
            let definition = &check.definition;
            let state = match &check.status {
                CheckStatus::Ready | CheckStatus::RetestRequired { .. } => {
                    let kind = match paused.filter(|attempt| attempt.key.check == definition.key) {
                        Some(attempt) if attempt.ready.is_some() => ui::StartKind::Resume,
                        Some(_) => ui::StartKind::Restart,
                        None => ui::StartKind::Start,
                    };
                    ui::CheckState::Runnable(kind)
                }
                CheckStatus::Deferred { reason } => ui::CheckState::Deferred(reason.clone().unwrap_or_else(|| "Deferred for later".into())),
                CheckStatus::Blocked { prerequisites } => ui::CheckState::Blocked(format!("Waiting for {}", prerequisites.join(", "))),
                CheckStatus::SetupBlocked { reason, .. } => ui::CheckState::SetupBlocked(reason.clone()),
                CheckStatus::NeedsRepair { .. } => ui::CheckState::NeedsRepair("Waiting for repair and retest".into()),
                CheckStatus::Passed { .. } => ui::CheckState::Passed,
                CheckStatus::ProvisionalPass { .. } => ui::CheckState::ProvisionalPass,
            };
            ui::Check {
                key: ui::CheckKey { id: definition.key.id.clone(), version: definition.key.version },
                group: definition.group.clone(), title: definition.title.clone(),
                instruction: if matches!(&snapshot.attempt, Some(active) if active.key.check == definition.key && active.phase == AttemptPhase::Decide) {
                    view.question.clone().unwrap_or_else(|| definition.expected_outcome.clone())
                } else {
                    definition.expected_outcome.clone()
                },
                has_report: snapshot.reports.iter().any(|report| report.attempt.check.id == definition.key.id),
                has_draft: false,
                result_detail: check_result_detail(&check.status),
                state,
            }
        }).collect(),
        phase,
        notice: view.problem.clone(),
        promotion: view.promotion_proof.as_ref().map(|proof| ui::Promotion {
            destination: destination.clone(), proof: proof.clone(),
        }),
        ready_base: Some(revision.ready_base.clone()),
        ref_outcomes: view.delivery.as_ref().map_or_else(Vec::new, |delivery| {
            let mut outcomes = vec![ref_outcome(
                &format!("Local {}", revision.ready_branch),
                &delivery.local_ready,
                &revision.candidate_sha,
            )];
            outcomes.push(match revision.destination {
                Destination::Local => "Origin ready · Outside this local-only promotion".into(),
                Destination::Origin { .. } => ref_outcome(
                    &format!("origin/{}", revision.ready_branch),
                    delivery.origin_ready.as_ref().unwrap_or(&review::RefObservation::Unchecked),
                    &revision.candidate_sha,
                ),
            });
            outcomes
        }),
        destination,
        can_refresh: snapshot.report_delivery.is_none() && snapshot.promotion.is_none()
            && !snapshot.promotion_blockers.contains(&ReviewBlocker::UndoPending),
    }
}

fn ref_outcome(label: &str, observed: &review::RefObservation, tested: &str) -> String {
    match observed {
        review::RefObservation::Unchecked => format!("{label} · Unverified"),
        review::RefObservation::Missing => format!("{label} · Ref missing"),
        review::RefObservation::At(sha) if sha == tested => {
            format!("{label} · Observed at reviewed revision {sha}")
        }
        review::RefObservation::At(sha) => format!("{label} · Observed at {sha}"),
    }
}

fn check_result_detail(status: &review::CheckStatus) -> Option<String> {
    use review::{CheckStatus, RetestReason};
    match status {
        CheckStatus::Passed { pass } => {
            let observed = format!(
                "Pass observed on {}. Qualifies for {}.",
                pass.observed_sha, pass.qualifying_sha,
            );
            Some(if let Some(from) = &pass.carried_from_sha {
                format!(
                    "Carried forward from {from}. The new commits did not touch the declared scope, and the setup and prerequisites still qualify. {observed}"
                )
            } else {
                observed
            })
        }
        CheckStatus::RetestRequired { reason } => Some(match reason {
            RetestReason::ReviewerRequested => "Retest requested by the reviewer".into(),
            RetestReason::PrerequisiteChanged { id } => {
                format!("Retest required because {id} changed")
            }
            RetestReason::DefinitionChanged => "Retest required because the check changed".into(),
            RetestReason::ImpactUnknownOrRelevant => {
                "Retest required because the new commits may affect this check".into()
            }
            RetestReason::BatchChanged => "Retest required for the new batch".into(),
        }),
        _ => None,
    }
}
