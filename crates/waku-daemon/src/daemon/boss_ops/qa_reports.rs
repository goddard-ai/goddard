use super::*;
use crate::guided_qa::ReviewObservation;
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
        if let QaReportAction::LinkRepair { id, repair } = &action {
            waku_vcs::qa_checks::verify_report_repair(&project_path, *id, repair)?;
        }
        let dispatch = matches!(action, QaReportAction::Send { .. });
        if dispatch {
            // This failure precedes the freeze, so the draft stays editable.
            anyhow::ensure!(
                self.boss.identity_and_session().1.is_some(),
                "Open Boss Chat before sending the report"
            );
        }

        let mut reports = self.boss.qa_report_action(project_id, action, |report| {
            // This callback runs under the draft journal lock. Claiming the
            // verdict before freezing ensures no prompt can be accepted
            // without a durable review delivery. If interrupted between the
            // two writes, retry reuses the claim or discard releases it.
            if dispatch {
                self.claim_qa_report_delivery(reviewer_id, report)
            } else {
                self.discard_interrupted_qa_report(reviewer_id, report)
            }
        })?;
        if dispatch
            && let Some(report) = reports.first()
            && report.delivery == QaReportDelivery::CheckingDelivery
        {
            self.claim_qa_report_delivery(reviewer_id, report)?;
            let id = report.id;
            // Replaying this exact payload uses the same ID at Boss Chat's
            // durable acceptance boundary. A routing failure can occur after
            // acceptance, so ask the acceptance journal for the receipt.
            let _ = self.submit_configured_chat_prompt(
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
                Vec::new(),
                None,
                events,
            );
            reports =
                self.boss
                    .qa_report_action(project_id, QaReportAction::Reconcile { id }, |_| Ok(()))?;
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
                delivery_id: report.id,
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
            && review.report_delivery.as_ref().is_some_and(|delivery| {
                delivery.report_id == report.id && delivery.delivery_id == report.id
            })
        {
            self.guided_qa().observe(
                &review.identity,
                review.candidate.id,
                ReviewObservation::ReportNotDelivered {
                    report_id: report.id,
                    delivery_id: report.id,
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
