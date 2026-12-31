use super::*;
use crate::{daemon::boss_chat_routing::ChatIntakeRejected, guided_qa::ReviewObservation};
use anyhow::ensure;
use base64::Engine as _;
use waku_protocol::{
    boss::BossResult,
    boss_chat::{Prompt, Routing},
    guided_qa::{AttemptKey, CheckKey},
    qa_reports::{QaReport, QaReportAction, QaReportDelivery},
};

impl WakuBackend {
    pub(in crate::daemon) fn handle_qa_report(
        &self,
        caller: Option<Uuid>,
        project_id: Uuid,
        reviewer_id: Uuid,
        action: QaReportAction,
        events: &EventSink,
    ) -> anyhow::Result<BossResult> {
        anyhow::ensure!(caller.is_none(), "Guided QA reports require a human client");
        let project_path = self
            .task_state
            .lock()
            .projects
            .iter()
            .find(|project| project.id == project_id && !project.temporary)
            .map(|project| project.path.clone())
            .context("The Guided QA project is unavailable")?;
        ensure!(
            reviewer_id == project_id,
            "This report belongs to a different reviewer"
        );
        if let QaReportAction::CaptureTarget { observation } = &action {
            let process_groups =
                self.qa_report_process_groups(project_id, reviewer_id, observation)?;
            return Ok(BossResult::QaReportCaptureTarget { process_groups });
        }
        if let QaReportAction::PutMedia {
            kind, data_base64, ..
        } = &action
        {
            use waku_protocol::qa_reports::{QA_REPORT_MAX_MEDIA_BYTES, QaReportMediaKind};
            ensure!(
                data_base64.len() <= QA_REPORT_MAX_MEDIA_BYTES.div_ceil(3) * 4,
                "The reviewed attachment exceeds the report media size limit"
            );
            let bytes = base64::engine::general_purpose::STANDARD.decode(data_base64)?;
            let valid = match kind {
                QaReportMediaKind::Screenshot => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                QaReportMediaKind::Recording => bytes.starts_with(b"GIF89a"),
            };
            ensure!(
                valid && bytes.len() <= QA_REPORT_MAX_MEDIA_BYTES,
                "Unsupported reviewed attachment format or size"
            );
        }
        if let QaReportAction::LinkRepair { id, repair } = &action {
            waku_vcs::qa_checks::verify_report_repair(&project_path, *id, repair)?;
        }
        let dispatch = matches!(action, QaReportAction::Send { .. });
        let _sender = dispatch
            .then(|| self.boss.qa_report_send_guard(project_id))
            .transpose()?;
        let mut first_dispatch = false;

        let mut reports = self.boss.qa_report_action_with_media(
            project_id,
            action,
            &self.attachments,
            |report| {
                // This callback runs under the draft journal lock. Claiming the
                // verdict before freezing ensures no prompt can be accepted
                // without a durable review delivery. If interrupted between the
                // two writes, retry reuses the claim or discard releases it.
                if dispatch {
                    self.release_rejected_qa_claim(reviewer_id, report)?;
                    self.claim_qa_report_delivery(reviewer_id, report)?;
                    first_dispatch = true;
                    Ok(())
                } else {
                    self.discard_interrupted_qa_report(reviewer_id, report)
                }
            },
        )?;
        if dispatch
            && let Some(report) = reports.first()
            && report.delivery == QaReportDelivery::CheckingDelivery
        {
            self.claim_qa_report_delivery(reviewer_id, report)?;
            let id = report.id;
            // Replaying this exact payload uses the same ID at Boss Chat's
            // durable acceptance boundary. A routing failure can occur after
            // acceptance, so ask the acceptance journal for the receipt.
            let result = self.submit_configured_chat_prompt(
                Prompt {
                    id,
                    text: report.boss_text(),
                    submitted_at: 0,
                    project_id: Some(project_id),
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Pending,
                },
                None,
                report.attachments(),
                None,
                events,
            );
            reports = if first_dispatch
                && result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.downcast_ref::<ChatIntakeRejected>().is_some())
            {
                self.boss
                    .reject_qa_report_delivery(project_id, id, report.revision)?
            } else {
                self.boss.qa_report_action_with_media(
                    project_id,
                    QaReportAction::Reconcile {
                        id,
                        abandon_unsent_revision: None,
                    },
                    &self.attachments,
                    |_| Ok(()),
                )?
            };
        }
        for report in &reports {
            self.release_rejected_qa_claim(reviewer_id, report)?;
        }
        self.link_recorded_qa_report(project_id, reviewer_id, &reports)?;
        Ok(BossResult::QaReports { reports })
    }

    fn claim_qa_report_delivery(&self, reviewer_id: Uuid, report: &QaReport) -> anyhow::Result<()> {
        let observation = &report.observation;
        let review = self
            .guided_qa()
            .snapshot(report.project_id, reviewer_id)?
            .context("Reopen the Guided QA review before sending")?;
        anyhow::ensure!(
            review.candidate.revision.candidate_sha == observation.observed_sha
                && review.identity.session_id == observation.session_id
                && review.candidate.id == observation.candidate_id,
            "This draft is pinned to its original QA build. Resume that attempt to send it."
        );
        self.guided_qa().observe(
            &review.identity,
            observation.candidate_id,
            ReviewObservation::BeginReportDelivery {
                attempt: AttemptKey {
                    session_id: observation.session_id,
                    candidate_id: observation.candidate_id,
                    attempt_id: observation.attempt_id,
                    check: CheckKey {
                        id: observation.check_id.clone(),
                        version: observation.check_version,
                    },
                },
                report_id: report.id,
                delivery_id: report.dispatch_id(),
            },
        )?;
        Ok(())
    }

    fn discard_interrupted_qa_report(
        &self,
        reviewer_id: Uuid,
        report: &QaReport,
    ) -> anyhow::Result<()> {
        if let Some(review) = self.guided_qa().snapshot(report.project_id, reviewer_id)?
            && let Some(delivery) = review.report_delivery
            && delivery.report_id == report.id
        {
            self.guided_qa().observe(
                &review.identity,
                review.candidate.id,
                ReviewObservation::ReportNotDelivered {
                    report_id: report.id,
                    delivery_id: delivery.delivery_id,
                },
            )?;
        }
        Ok(())
    }

    fn release_rejected_qa_claim(
        &self,
        reviewer_id: Uuid,
        report: &QaReport,
    ) -> anyhow::Result<()> {
        if report.delivery == QaReportDelivery::Draft
            && let Some(rejected) = report.rejected_delivery_id
            && let Some(review) = self.guided_qa().snapshot(report.project_id, reviewer_id)?
            && let Some(delivery) = review.report_delivery
            && delivery.report_id == report.id
            && delivery.delivery_id == rejected
        {
            self.guided_qa().observe(
                &review.identity,
                review.candidate.id,
                ReviewObservation::ReportNotDelivered {
                    report_id: report.id,
                    delivery_id: delivery.delivery_id,
                },
            )?;
        }
        Ok(())
    }

    fn link_recorded_qa_report(
        &self,
        project_id: Uuid,
        reviewer_id: Uuid,
        reports: &[QaReport],
    ) -> anyhow::Result<()> {
        if reports
            .iter()
            .any(|report| matches!(report.delivery, QaReportDelivery::Recorded { .. }))
            && let Some(review) = self.guided_qa().snapshot(project_id, reviewer_id)?
            && let Some(pending) = review.report_delivery
            && let Some(report) = reports.iter().find(|report| report.id == pending.report_id)
            && let QaReportDelivery::Recorded { message_id } = report.delivery
        {
            self.guided_qa().observe(
                &review.identity,
                review.candidate.id,
                ReviewObservation::ReportRecorded {
                    report_id: report.id,
                    delivery_id: pending.delivery_id,
                    boss_message_id: message_id,
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn report_rpc_rejection_restores_edits_and_releases_the_verdict() -> anyhow::Result<()> {
        use crate::guided_qa::{PreparedReview, ReviewObservation};
        use waku_git::git_commit::git_stdout;
        use waku_protocol::{
            Command, Request, ResponsePayload,
            boss::{BossOperation, BossResult},
            guided_qa::{Destination, ReviewAction, ReviewIdentity, ReviewRequest, Revision},
            qa_reports::{QaReport, QaReportAction, QaReportDelivery, QaReportObservation},
        };

        let root = std::env::temp_dir().join(format!("goddard-qa-report-rpc-{}", Uuid::new_v4()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let (mut backend, _) = crate::daemon::tests::surface_test_backend(&root);
        let mut settings = backend.settings.get();
        settings.boss_experiment_enabled = true;
        backend.settings.replace(settings)?;
        backend.boss =
            std::sync::Arc::new(crate::boss::BossService::open(root.join("report-boss"))?);
        let project = root.join("repo");
        let git = |args: &[&str]| git_stdout(&project, args);
        git(&["init", "-b", "main"])?;
        git(&["config", "user.name", "QA Fixture"])?;
        git(&["config", "user.email", "qa@example.test"])?;
        git(&["commit", "--allow-empty", "-m", "base"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        let origin = root.join("origin.git");
        std::fs::create_dir(&origin)?;
        git_stdout(&origin, &["init", "--bare", "-b", "main"])?;
        git(&[
            "remote",
            "add",
            "origin",
            origin.to_str().context("fixture path")?,
        ])?;
        git(&["push", "origin", "main"])?;
        git(&["remote", "set-head", "origin", "main"])?;
        let branches = waku_vcs::qa_checks::Branches {
            pending: "pending".into(),
            ready: "ready".into(),
            sync: false,
        };
        branches.configure(&project)?;
        git(&["switch", "pending"])?;
        waku_vcs::qa_checks::cli(
            &project,
            &["add".into(), "--text".into(), "Pin the fixture".into()],
        )?;
        git(&["commit", "--allow-empty", "-m", "tested"])?;
        let sha = git(&["rev-parse", "HEAD"])?;
        waku_vcs::qa_checks::attach(&project, &branches, &base, &sha)?;
        let project_id = backend.task_state.lock().projects[0].id;
        let identity = ReviewIdentity {
            project_id,
            reviewer_id: project_id,
            session_id: Uuid::new_v4(),
        };
        let checkout = root.join("tested");
        git(&[
            "worktree",
            "add",
            "--detach",
            checkout.to_str().context("fixture path")?,
            &sha,
        ])?;
        let prepared = PreparedReview::replay(
            &project,
            &checkout,
            Revision {
                ready_base: base,
                candidate_sha: sha.clone(),
                pending_branch: branches.pending,
                ready_branch: branches.ready,
                destination: Destination::Local,
            },
            Default::default(),
            None,
        )?;
        let review = backend.guided_qa().create(identity.clone(), prepared)?;
        let target_id = Uuid::new_v4();
        let check = review.checks[0].definition.key.clone();
        let review = backend.guided_qa().apply(
            project_id,
            project_id,
            ReviewRequest {
                session_id: identity.session_id,
                generation: review.generation,
                candidate_id: review.candidate.id,
                operation_id: Uuid::new_v4(),
                action: ReviewAction::Start { check, target_id },
            },
        )?;
        let attempt = review.attempt.unwrap().key;
        backend.guided_qa().observe(
            &identity,
            review.candidate.id,
            ReviewObservation::PreparationFailed {
                attempt: attempt.clone(),
                target_id,
                reason: "The fixture could not start".into(),
            },
        )?;

        let report = QaReport::draft(
            project_id,
            QaReportObservation {
                session_id: identity.session_id,
                candidate_id: review.candidate.id,
                attempt_id: attempt.attempt_id,
                check_id: attempt.check.id,
                check_version: attempt.check.version,
                check_title: "Pin Atlas".into(),
                observed_sha: sha,
                scenario: None,
                follows_report: None,
            },
        );
        let call = |action| -> anyhow::Result<QaReport> {
            let result = backend.handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::Boss {
                        operation: BossOperation::QaReport {
                            project_id,
                            reviewer_id: project_id,
                            action,
                        },
                    },
                },
                waku_server::EventSink::detached(),
                None,
            )?;
            let ResponsePayload::Boss {
                result: BossResult::QaReports { mut reports },
            } = result
            else {
                anyhow::bail!("unexpected report response")
            };
            reports.pop().context("missing report")
        };
        let save = |revision, description: &str| QaReportAction::SaveDraft {
            id: report.id,
            revision,
            observation: report.observation.clone(),
            description: description.into(),
            include_scenario: false,
        };
        let draft = call(save(0, "First description"))?;
        let rejected = call(QaReportAction::Send {
            id: draft.id,
            revision: draft.revision,
        })?;
        assert_eq!(rejected.delivery, QaReportDelivery::Draft);
        assert_eq!(rejected.rejected_delivery_id, Some(draft.dispatch_id()));
        assert!(
            backend
                .guided_qa()
                .snapshot(project_id, project_id)?
                .unwrap()
                .report_delivery
                .is_none()
        );
        let edited = call(save(rejected.revision, "Revised description"))?;
        assert_eq!(edited.description, "Revised description");
        assert!(backend.boss.accepted_chat_submission(edited.id).is_none());
        Ok(())
    }
}
