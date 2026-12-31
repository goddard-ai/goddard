//! Report editor and receipt panel. Mounted by the Guided QA window.
//! The parent owns attempt lifetimes and applies recorded receipts to review state.
#![allow(dead_code)] // Wired by the Guided QA window integration.

mod capture;
mod media;

use super::{Theme, hairline, settings};
use crate::{
    input::{InputEvent, TextInput},
    ui::style::{DesktopStyle, TextRole},
};
use anyhow::Context as _;
use base64::Engine as _;
use gpui::{prelude::*, *};
use uuid::Uuid;
use waku_client::{Command, DaemonClient, DaemonSupervisor, ResponsePayload};
use waku_protocol::{
    boss::{BossOperation, BossResult},
    qa_reports::{
        QA_REPORT_MAX_DESCRIPTION_BYTES, QaReport, QaReportAction, QaReportDelivery,
        QaReportMediaKind,
    },
};

/// Call off the UI thread. List also reconciles any outstanding sends whose
/// message has already been durably accepted by Boss Chat.
pub(super) fn request_reports(
    client: &DaemonClient,
    project_id: Uuid,
    reviewer_id: Uuid,
    action: QaReportAction,
) -> anyhow::Result<Vec<QaReport>> {
    let response = client.request(
        Uuid::nil(),
        Uuid::nil(),
        Command::Boss {
            operation: BossOperation::QaReport {
                project_id,
                reviewer_id,
                action,
            },
        },
    )?;
    match response {
        ResponsePayload::Boss {
            result: BossResult::QaReports { reports },
        } => Ok(reports),
        _ => anyhow::bail!("The daemon does not support Guided QA reports"),
    }
}

pub(super) enum ReportPaneEvent {
    Updated(QaReport),
    Back,
    Discarded(Uuid),
    OpenBossMessage(Uuid),
}

pub(super) struct ReportPane {
    daemon: DaemonSupervisor,
    reviewer_id: Uuid,
    saved: QaReport,
    editor: Entity<TextInput>,
    include_scenario: bool,
    allow_dispatch: bool,
    busy: bool,
    pending_save: Option<QaReportAction>,
    uncertain: bool,
    error: Option<String>,
    media: media::State,
    _edits: Subscription,
}

impl EventEmitter<ReportPaneEvent> for ReportPane {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Save,
    Send,
    Reconcile,
    Discard,
    PutMedia(QaReportMediaKind),
    DropMedia(QaReportMediaKind),
}

impl ReportPane {
    pub(super) fn new(
        daemon: DaemonSupervisor,
        reviewer_id: Uuid,
        saved: QaReport,
        allow_dispatch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = TextInput::new(window, cx)
                .accessibility_label("Show Boss what went wrong")
                .placeholder("Describe what you did and what happened")
                .multi_line()
                .auto_height()
                .max_lines(8)
                .tab_index(0)
                .read_only(saved.delivery != QaReportDelivery::Draft);
            editor.set_content(saved.description.clone(), cx);
            editor
        });
        window.focus(&editor.read(cx).focus_handle(cx), cx);
        if allow_dispatch
            && saved.delivery == QaReportDelivery::Draft
            && !daemon.is_remote()
            && cfg!(target_os = "macos")
        {
            media::keep_tested_target(&daemon, reviewer_id, &saved, cx);
        }
        let edits = cx.subscribe(&editor, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Edited) {
                this.save(cx);
                cx.notify();
            }
        });
        Self {
            daemon,
            reviewer_id,
            include_scenario: saved.include_scenario,
            allow_dispatch,
            saved,
            editor,
            busy: false,
            pending_save: None,
            uncertain: false,
            error: None,
            media: media::State::default(),
            _edits: edits,
        }
    }

    /// The window uses this before discarding the editor entity on close,
    /// refresh, or navigation. A persisted pending delivery can be recovered
    /// by listing reports when the session is opened again.
    pub(super) fn can_leave(&self, cx: &App) -> bool {
        !self.busy && self.media.job.is_none() && self.pending_save.is_none() && !self.dirty(cx)
    }

    /// The review holds verdict changes while this report is dispatching or
    /// while the daemon still needs to reconcile its receipt.
    pub(super) fn delivery_pending(&self) -> bool {
        self.uncertain || self.saved.delivery == QaReportDelivery::CheckingDelivery
    }

    fn dirty(&self, cx: &App) -> bool {
        self.editor.read(cx).content() != self.saved.description
            || self.include_scenario != self.saved.include_scenario
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || (self.pending_save.is_none() && !self.dirty(cx))
            || self.saved.delivery != QaReportDelivery::Draft
        {
            return;
        }
        if self.pending_save.is_none()
            && self.editor.read(cx).content().len() > QA_REPORT_MAX_DESCRIPTION_BYTES
        {
            self.error = Some("Shorten the report description to save it (16 KiB limit).".into());
            return;
        }
        self.run(Request::Save, cx);
    }

    fn ready_to_send(&self, cx: &App) -> bool {
        self.allow_dispatch
            && self.can_leave(cx)
            && !self.media.has_unreviewed_media()
            && self.saved.revision != 0
            && self.saved.description.chars().any(char::is_alphanumeric)
    }

    fn run(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.busy
            || (request == Request::Send && !self.ready_to_send(cx))
            || (request == Request::Discard && self.pending_save.is_some())
        {
            return;
        }
        let id = self.saved.id;
        let revision = self.saved.revision;
        let mut action = match request {
            Request::Save => self
                .pending_save
                .get_or_insert_with(|| QaReportAction::SaveDraft {
                    id,
                    revision,
                    observation: self.saved.observation.clone(),
                    description: self.editor.read(cx).content().to_owned(),
                    include_scenario: self.include_scenario,
                })
                .clone(),
            Request::Send => QaReportAction::Send { id, revision },
            Request::Reconcile => QaReportAction::Reconcile {
                id,
                abandon_unsent_revision: self.uncertain.then_some(revision),
            },
            Request::Discard => QaReportAction::DiscardDraft { id, revision },
            Request::PutMedia(kind) => QaReportAction::PutMedia {
                id,
                revision,
                kind,
                data_base64: String::new(),
            },
            Request::DropMedia(kind) => QaReportAction::DropMedia { id, revision, kind },
        };
        let approved_preview = if matches!(request, Request::PutMedia(_)) {
            self.media
                .preview
                .as_ref()
                .map(|preview| preview.image.clone())
        } else {
            None
        };
        self.busy = true;
        if request != Request::Reconcile {
            self.error = None;
        }
        if request == Request::Send {
            self.uncertain = true;
            self.set_read_only(true, cx);
        }
        let daemon = self.daemon.clone();
        let project_id = self.saved.project_id;
        let reviewer_id = self.reviewer_id;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let QaReportAction::PutMedia { data_base64, .. } = &mut action {
                        let image = approved_preview.context("Review the attachment before adding it")?;
                        *data_base64 = base64::engine::general_purpose::STANDARD.encode(image.bytes());
                    }
                    request_reports(&daemon.client(), project_id, reviewer_id, action).and_then(
                        |mut reports| {
                            if request == Request::Discard {
                                return Ok(None);
                            }
                            anyhow::ensure!(
                                reports.len() == 1 && reports[0].id == id,
                                "The daemon did not return the requested QA report"
                            );
                            Ok(reports.pop())
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(report)) => {
                        this.uncertain = false;
                        if matches!(report.delivery, QaReportDelivery::Recorded { .. }) {
                            this.error = None;
                        } else if report.delivery == QaReportDelivery::Draft
                            && report.dispatch_id() != this.saved.dispatch_id()
                        {
                            this.error = Some("The send ended before Boss Chat recorded it. Edit the draft or try sending again.".into());
                        }
                        this.set_read_only(report.delivery != QaReportDelivery::Draft, cx);
                        this.saved = report;
                        cx.emit(ReportPaneEvent::Updated(this.saved.clone()));
                        // Edits made while the write was in flight are sent
                        // together using the acknowledged draft revision.
                        if request == Request::Save {
                            this.pending_save = None;
                        }
                        if matches!(request, Request::PutMedia(_) | Request::DropMedia(_)) {
                            this.media.preview = None;
                        }
                        this.save(cx);
                    }
                    Ok(None) => cx.emit(ReportPaneEvent::Discarded(id)),
                    Err(error) => {
                        this.error = Some(error.to_string());
                        if request == Request::Send {
                            this.run(Request::Reconcile, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_read_only(&self, read_only: bool, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_read_only(read_only);
            cx.notify();
        });
    }
}

impl Render for ReportPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        let observation = &self.saved.observation;
        let checking = self.delivery_pending();
        let recorded = matches!(self.saved.delivery, QaReportDelivery::Recorded { .. });
        let status = if recorded && self.saved.repairs.is_empty() {
            Some("Waiting for repair")
        } else if recorded {
            Some("Retest required")
        } else if checking {
            Some("Checking delivery. The report keeps its original build and delivery ID.")
        } else if self.busy {
            Some("Saving draft…")
        } else if self.saved.revision != 0 && !self.dirty(cx) {
            Some("Draft saved")
        } else {
            None
        };
        let button = |id,
                      label: &str,
                      enabled,
                      cx: &mut Context<Self>,
                      activate: fn(&mut Self, &mut Context<Self>)| {
            settings::settings_button(
                id,
                label.into(),
                enabled,
                false,
                false,
                theme,
                cx,
                move |pane, _, cx| activate(pane, cx),
            )
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .ui_text(TextRole::Action)
                    .child(observation.check_title.clone()),
            )
            .child(
                div()
                    .text_color(theme.text_secondary)
                    .child(format!("Observed build {}", observation.observed_sha,)),
            )
            .child(div().text_color(theme.text_secondary).child(format!(
                "Check {} · version {} · attempt {} · QA session {}",
                observation.check_id,
                observation.check_version,
                observation.attempt_id,
                observation.session_id,
            )))
            .when_some(observation.follows_report, |body, id| {
                body.child(
                    div()
                        .text_color(theme.text_secondary)
                        .child(format!("Retest of report {id}")),
                )
            })
            .child(div().ui_text(TextRole::Action).child(if recorded {
                "Report sent to Boss"
            } else {
                "Show Boss what went wrong"
            }))
            .child(
                div()
                    .min_h(px(64.))
                    .p(px(8.))
                    .border(hairline())
                    .border_color(theme.border_strong)
                    .rounded(px(8.))
                    .child(self.editor.clone()),
            );

        if let Some(scenario) = &observation.scenario {
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .items_center()
                    .child(div().child(format!(
                        "Scenario {scenario} · {}",
                        if self.include_scenario {
                            "Included"
                        } else {
                            "Omitted"
                        }
                    )))
                    .when(!checking && !recorded, |row| {
                        row.child(button(
                            "qa-report-scenario",
                            if self.include_scenario {
                                "Omit scenario"
                            } else {
                                "Include scenario"
                            },
                            true,
                            cx,
                            |pane, cx| {
                                pane.include_scenario = !pane.include_scenario;
                                pane.save(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        }
        body = body.child(self.render_media(!recorded && !checking, cx));
        if let QaReportDelivery::Recorded { message_id } = self.saved.delivery {
            body = body.child(
                div()
                    .text_color(theme.text_secondary)
                    .child(format!("Boss Chat message {message_id}")),
            );
            if let Some(repair) = self.saved.repairs.last() {
                body = body.child(div().text_color(theme.text_secondary).child(format!(
                    "Repair build {} · retest check version {}",
                    repair.landed_sha, repair.retest_check_version,
                )));
            }
        }
        if !self.allow_dispatch && self.saved.delivery == QaReportDelivery::Draft {
            body = body.child("This draft is saved with its original build and attempt.");
        }
        if let Some(status) = status {
            body = body.child(div().text_color(theme.text_secondary).child(status));
        }
        if let Some(error) = &self.error {
            body = body.child(div().text_color(theme.danger).child(error.clone()));
        }
        let mut actions = div().flex().flex_wrap().gap(px(8.));
        if let QaReportDelivery::Recorded { message_id } = self.saved.delivery {
            actions = actions.child(settings::settings_button(
                "qa-report-open-boss",
                "Open in Boss Chat".into(),
                true,
                false,
                false,
                theme,
                cx,
                move |_, _, cx| cx.emit(ReportPaneEvent::OpenBossMessage(message_id)),
            ));
        } else if checking {
            actions = actions.child(button(
                "qa-report-reconcile",
                "Check delivery",
                !self.busy,
                cx,
                |pane, cx| {
                    pane.run(Request::Reconcile, cx);
                },
            ));
            actions = actions.child(button(
                "qa-report-retry-send",
                "Retry send",
                !self.busy,
                cx,
                |pane, cx| {
                    pane.run(Request::Send, cx);
                },
            ));
        } else {
            actions = actions.child(button(
                "qa-report-send",
                "Send to Boss",
                self.ready_to_send(cx),
                cx,
                |pane, cx| {
                    pane.run(Request::Send, cx);
                },
            ));
            if (self.dirty(cx) || self.pending_save.is_some()) && !self.busy {
                actions = actions.child(button(
                    "qa-report-save",
                    "Retry save",
                    true,
                    cx,
                    |pane, cx| pane.save(cx),
                ));
            }
            actions = actions.child(button(
                "qa-report-discard",
                "Discard draft",
                !self.busy && self.media.job.is_none() && self.pending_save.is_none(),
                cx,
                |pane, cx| {
                    pane.run(Request::Discard, cx);
                },
            ));
        }
        actions = actions.child(button(
            "qa-report-back",
            "Back",
            self.can_leave(cx) && !checking,
            cx,
            |pane, cx| {
                if pane.can_leave(cx) && !pane.delivery_pending() {
                    cx.emit(ReportPaneEvent::Back);
                }
            },
        ));
        body.child(actions)
    }
}
