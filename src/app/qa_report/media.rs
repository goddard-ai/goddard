use super::{ReportPane, Request, Theme, capture, settings};
use crate::ui::style::{DesktopStyle, TextRole};
use anyhow::{Context as _, Result, ensure};
use gpui::{prelude::*, *};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
use waku_client::{Command, DaemonSupervisor, ResponsePayload};
use waku_protocol::{
    boss::{BossOperation, BossResult},
    qa_reports::{QaReportAction, QaReportDelivery, QaReportMedia, QaReportMediaKind},
};

#[derive(Default)]
pub(super) struct State {
    pub preview: Option<Preview>,
    pub job: Option<Job>,
}

pub(super) struct Preview {
    capture: Option<Arc<capture::Capture>>,
    pub image: Arc<Image>,
    pub kind: QaReportMediaKind,
    mask: u16,
    still: Option<(usize, Arc<Image>)>,
}

pub(super) struct Job {
    kind: QaReportMediaKind,
    stop: Arc<AtomicBool>,
    elapsed: Duration,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl State {
    pub fn has_unreviewed_media(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| preview.capture.is_some())
    }
}

impl ReportPane {
    fn take_media(&mut self, kind: QaReportMediaKind, cx: &mut Context<Self>) {
        if !self.can_capture_media() {
            return;
        }
        if self.saved.revision == 0 {
            self.run(Request::Save, cx);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.media.job = Some(Job {
            kind,
            stop: stop.clone(),
            elapsed: Duration::ZERO,
        });
        self.error = None;
        let daemon = self.daemon.clone();
        let report = self.saved.clone();
        let reviewer_id = self.reviewer_id;
        cx.spawn(async move |this, cx| {
            let params = Arc::new((daemon, report.observation, report.project_id));
            let mut target = None;
            let mut frames = Vec::new();
            let began = Instant::now();
            let recording = kind == QaReportMediaKind::Recording;
            let dimension = if recording { 640 } else { 1600 };
            let capture: Result<Option<Preview>> = async {
                loop {
                    if stop.load(Ordering::Relaxed) || began.elapsed() >= capture::RECORDING_LIMIT {
                        break;
                    }
                    let params = params.clone();
                    let first = frames.is_empty();
                    let start = Instant::now();
                    let (next_target, frame) = cx
                        .background_executor()
                        .spawn(async move {
                            let groups = || {
                                process_groups(&params.0, params.2, reviewer_id, params.1.clone())
                            };
                            let expected = groups()?;
                            if first {
                                capture::request_permission()?;
                            }
                            let frame = capture::frame(&expected, &mut target, dimension)?;
                            ensure!(
                                expected == groups()?,
                                "The tested window changed during capture."
                            );
                            Ok::<_, anyhow::Error>((target, frame))
                        })
                        .await?;
                    target = next_target;
                    frames.push(frame);
                    if !recording {
                        break;
                    }
                    if this
                        .update(cx, |pane, cx| {
                            if let Some(job) = &mut pane.media.job {
                                job.elapsed = began.elapsed();
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return Ok(None);
                    }
                    cx.background_executor()
                        .timer(capture::FRAME_INTERVAL.saturating_sub(start.elapsed()))
                        .await;
                }
                if frames.is_empty() {
                    return Ok(None);
                }
                cx.background_executor()
                    .spawn(async move {
                        let capture = Arc::new(capture::Capture { kind, frames });
                        let image = preview_image(kind, capture.encode(0)?);
                        Ok(Some(Preview {
                            capture: Some(capture),
                            image,
                            kind,
                            mask: 0,
                            still: None,
                        }))
                    })
                    .await
            }
            .await;
            let _ = this.update(cx, |pane, cx| {
                pane.media.job = None;
                match capture {
                    Ok(Some(preview)) => pane.media.preview = Some(preview),
                    Ok(None) => {}
                    Err(error) => pane.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn can_capture_media(&self) -> bool {
        self.allow_dispatch
            && !self.daemon.is_remote()
            && !self.busy
            && !self.delivery_pending()
            && self.media.job.is_none()
            && !self.media.has_unreviewed_media()
    }

    fn redact_media(&mut self, cell: usize, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.media.preview else {
            return;
        };
        let Some(capture) = preview.capture.clone() else {
            return;
        };
        let mask = preview.mask ^ (1 << cell);
        let kind = preview.kind;
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { capture.encode(mask).map(|bytes| preview_image(kind, bytes)) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                if let Some(preview) = &mut pane.media.preview {
                    match result {
                        Ok(image) => {
                            preview.mask = mask;
                            preview.image = image;
                            preview.still = None;
                        }
                        Err(error) => pane.error = Some(error.to_string()),
                    }
                }
                pane.save(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn view_approved_media(&mut self, media: QaReportMedia, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let attachment = media.attachment;
                    let bytes = attachment
                        .blob_reference
                        .as_deref()
                        .and_then(|reference| {
                            waku_client::persistence::read_remote_reference(
                                reference,
                                Some(&attachment.path),
                                &daemon,
                            )
                        })
                        .context("The reviewed attachment is unavailable.")?;
                    Ok::<_, anyhow::Error>(Preview {
                        image: preview_image(media.kind, bytes),
                        mask: 0,
                        still: None,
                        capture: None,
                        kind: media.kind,
                    })
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                match result {
                    Ok(preview) => pane.media.preview = Some(preview),
                    Err(error) => pane.error = Some(error.to_string()),
                }
                pane.save(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn view_recording_frame(&mut self, advance: bool, cx: &mut Context<Self>) {
        let Some(preview) = &self.media.preview else {
            return;
        };
        let current = preview.still.as_ref().map(|(index, _)| *index);
        let index = if advance {
            current.map_or(0, |index| index + 1)
        } else {
            current.unwrap_or(0).saturating_sub(1)
        };
        let source = preview.image.clone();
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    use image::AnimationDecoder as _;
                    let reader = std::io::Cursor::new(source.bytes());
                    let Some(frame) = image::codecs::gif::GifDecoder::new(reader)?
                        .into_frames()
                        .nth(index)
                    else {
                        return Ok(None);
                    };
                    let mut bytes = Vec::new();
                    frame?.into_buffer().write_to(
                        &mut std::io::Cursor::new(&mut bytes),
                        image::ImageFormat::Png,
                    )?;
                    Ok::<_, anyhow::Error>(Some(preview_image(
                        QaReportMediaKind::Screenshot,
                        bytes,
                    )))
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.busy = false;
                if let Some(preview) = &mut pane.media.preview {
                    match result {
                        Ok(Some(frame)) => preview.still = Some((index, frame)),
                        Ok(None) => {}
                        Err(error) => pane.error = Some(error.to_string()),
                    }
                }
                pane.save(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_media(&self, editable: bool, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let action = |id: &'static str,
                      label: String,
                      enabled,
                      cx: &mut Context<Self>,
                      apply: fn(&mut Self, &mut Context<Self>)| {
            settings::settings_button(
                id,
                label,
                enabled,
                false,
                false,
                theme,
                cx,
                move |pane, _, cx| apply(pane, cx),
            )
        };
        let mut panel = div().flex().flex_col().gap(px(8.));
        if editable {
            if let Some(job) = &self.media.job {
                panel = panel.child(if job.kind == QaReportMediaKind::Recording {
                    format!(
                        "Recording tested window · {}s · audio off",
                        job.elapsed.as_secs()
                    )
                } else {
                    "Capturing tested window…".into()
                });
                if job.kind == QaReportMediaKind::Recording {
                    panel = panel.child(action(
                        "qa-stop-recording",
                        "Stop recording".into(),
                        !job.stop.load(Ordering::Relaxed),
                        cx,
                        |pane, cx| {
                            if let Some(job) = &pane.media.job {
                                job.stop.store(true, Ordering::Relaxed);
                            }
                            cx.notify();
                        },
                    ));
                }
            } else if cfg!(target_os = "macos") && !self.daemon.is_remote() && self.allow_dispatch {
                panel = panel.child(div().flex().flex_wrap().gap(px(8.))
                    .child(action("qa-report-screenshot", "Screenshot".into(), self.can_capture_media(), cx,
                        |pane, cx| pane.take_media(QaReportMediaKind::Screenshot, cx)))
                    .child(action("qa-report-record", "Record app".into(), self.can_capture_media(), cx,
                        |pane, cx| pane.take_media(QaReportMediaKind::Recording, cx))))
                    .child(div().text_color(theme.text_secondary)
                        .child("Capture the tested window only. Recordings stop after 15 seconds and have no audio."));
            } else {
                panel = panel.child("Tested-window capture is unavailable for this report.");
            }
        }
        for media in &self.saved.media {
            let kind = media.kind;
            let media = media.clone();
            let enabled =
                !self.busy && self.media.job.is_none() && !self.media.has_unreviewed_media();
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(format!("{} · reviewed", kind.file_name()))
                    .child(settings::settings_button(
                        (SharedString::from(kind.file_name()), 0usize),
                        "Preview".into(),
                        enabled,
                        false,
                        false,
                        theme,
                        cx,
                        move |pane, _, cx| pane.view_approved_media(media.clone(), cx),
                    ))
                    .when(editable, |row| {
                        row.child(settings::settings_button(
                            (SharedString::from(kind.file_name()), 1usize),
                            "Remove".into(),
                            enabled,
                            false,
                            false,
                            theme,
                            cx,
                            move |pane, _, cx| pane.run(Request::DropMedia(kind), cx),
                        ))
                    }),
            );
        }
        if let Some(preview) = &self.media.preview {
            panel = panel
                .child(
                    div()
                        .ui_text(TextRole::Action)
                        .child(preview.kind.file_name()),
                )
                .child(
                    img(preview
                        .still
                        .as_ref()
                        .map_or_else(|| preview.image.clone(), |(_, frame)| frame.clone()))
                    .w_full()
                    .h(px(240.))
                    .object_fit(ObjectFit::Contain),
                );
            if preview.kind == QaReportMediaKind::Recording {
                let index = preview.still.as_ref().map(|(index, _)| *index);
                panel = panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(action(
                            "qa-report-previous-frame",
                            "Previous frame".into(),
                            !self.busy && index.is_some_and(|index| index > 0),
                            cx,
                            |pane, cx| pane.view_recording_frame(false, cx),
                        ))
                        .child(action(
                            "qa-report-next-frame",
                            if index.is_some() {
                                "Next frame"
                            } else {
                                "Step through frames"
                            }
                            .into(),
                            !self.busy,
                            cx,
                            |pane, cx| pane.view_recording_frame(true, cx),
                        ))
                        .when_some(index, |row, index| {
                            row.child(format!("Frame {}", index + 1))
                        }),
                );
            }
            if preview.capture.is_some() {
                panel = panel.child("Select cells to cover the same area in every frame. Cell 1 starts at the top left.");
                for row in 0..capture::REDACTION_COLUMNS {
                    let mut cells = div().flex().flex_wrap().gap(px(4.));
                    for column in 0..capture::REDACTION_COLUMNS {
                        let cell = row * capture::REDACTION_COLUMNS + column;
                        let covered = preview.mask & (1 << cell) != 0;
                        cells = cells.child(settings::settings_button(
                            ("qa-report-redact", cell),
                            format!(
                                "{} {}",
                                if covered { "Show cell" } else { "Cover cell" },
                                cell + 1
                            )
                            .into(),
                            !self.busy,
                            false,
                            true,
                            theme,
                            cx,
                            move |pane, _, cx| pane.redact_media(cell, cx),
                        ));
                    }
                    panel = panel.child(cells);
                }
                let kind = preview.kind;
                panel = panel.child(settings::settings_button(
                    "qa-report-attach-reviewed",
                    "Attach reviewed preview".into(),
                    !self.busy && self.saved.revision != 0 && self.pending_save.is_none(),
                    false,
                    false,
                    theme,
                    cx,
                    move |pane, _, cx| pane.run(Request::PutMedia(kind), cx),
                ));
            }
            panel = panel.child(action(
                "qa-report-close-preview",
                if preview.capture.is_some() {
                    "Discard capture"
                } else {
                    "Close preview"
                }
                .into(),
                !self.busy,
                cx,
                |pane, cx| {
                    pane.media.preview = None;
                    cx.notify();
                },
            ));
        }
        panel
    }
}

pub(super) fn keep_tested_target(
    daemon: &DaemonSupervisor,
    reviewer_id: Uuid,
    report: &waku_protocol::qa_reports::QaReport,
    cx: &mut Context<ReportPane>,
) {
    let daemon = daemon.clone();
    let observation = report.observation.clone();
    let project = report.project_id;
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            if !this
                .read_with(cx, |pane, _| pane.saved.delivery == QaReportDelivery::Draft)
                .unwrap_or(false)
            {
                break;
            }
            let daemon = daemon.clone();
            let observation = observation.clone();
            if cx
                .background_executor()
                .spawn(async move { process_groups(&daemon, project, reviewer_id, observation) })
                .await
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

fn process_groups(
    daemon: &DaemonSupervisor,
    project_id: Uuid,
    reviewer_id: Uuid,
    observation: waku_protocol::qa_reports::QaReportObservation,
) -> Result<Vec<i32>> {
    match daemon.client().request(
        Uuid::nil(),
        Uuid::nil(),
        Command::Boss {
            operation: BossOperation::QaReport {
                project_id,
                reviewer_id,
                action: QaReportAction::CaptureTarget { observation },
            },
        },
    )? {
        ResponsePayload::Boss {
            result: BossResult::QaReportCaptureTarget { process_groups },
        } => Ok(process_groups),
        _ => anyhow::bail!("The daemon does not support tested-window capture."),
    }
}

fn preview_image(kind: QaReportMediaKind, bytes: Vec<u8>) -> Arc<Image> {
    let format = match kind {
        QaReportMediaKind::Screenshot => ImageFormat::PNG,
        QaReportMediaKind::Recording => ImageFormat::GIF,
    };
    Arc::new(Image::from_bytes(format, bytes))
}
