use super::{BossService, atomic_write};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io};
use uuid::Uuid;
use waku_protocol::qa_reports::{
    QA_REPORT_MAX_DESCRIPTION_BYTES, QaReport, QaReportAction, QaReportDelivery,
};

#[derive(Deserialize, Serialize)]
struct Journal {
    version: u8,
    reports: BTreeMap<Uuid, QaReport>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            version: 1,
            reports: BTreeMap::new(),
        }
    }
}

impl BossService {
    /// Drafts live outside Boss Chat state so subscriptions and agent context
    /// cannot expose them. A project journal is updated under a file lock
    /// shared by daemon hosts. Release the lock before dispatching to Boss.
    pub fn qa_report_action(
        &self,
        project_id: Uuid,
        action: QaReportAction,
        before_dispatch_change: impl FnOnce(&QaReport) -> Result<()>,
    ) -> Result<Vec<QaReport>> {
        let root = self.root.join("qa-reports");
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&root)?;
        let mut options = fs::OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(root.join(format!("{project_id}.lock")))?;
        lock.lock()?;
        let path = root.join(format!("{project_id}.json"));
        let prior = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let mut journal: Journal = prior
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .context("Could not read the Guided QA report journal")?
            .unwrap_or_default();
        ensure!(
            journal.version == 1,
            "Unsupported Guided QA report journal version"
        );
        let reports = journal.apply(project_id, action, before_dispatch_change, |report| {
            self.accepted_chat_submission(report.id)
                .is_some_and(|saved| {
                    saved.message.content == report.boss_text()
                        && saved.message.attachments.is_empty()
                        && saved.message.atoms.is_empty()
                })
        })?;
        let bytes = serde_json::to_vec(&journal)?;
        if prior.as_deref() != Some(bytes.as_slice())
            && (prior.is_some() || !journal.reports.is_empty())
        {
            atomic_write(&path, &bytes)?;
            #[cfg(unix)]
            fs::File::open(&root)?.sync_all()?;
        }
        Ok(reports)
    }
}

impl Journal {
    fn apply(
        &mut self,
        project_id: Uuid,
        action: QaReportAction,
        before_dispatch_change: impl FnOnce(&QaReport) -> Result<()>,
        accepted: impl Fn(&QaReport) -> bool,
    ) -> Result<Vec<QaReport>> {
        let report = match action {
            QaReportAction::List => {
                return Ok(self
                    .reports
                    .values_mut()
                    .map(|report| {
                        reconcile(report, &accepted);
                        report.clone()
                    })
                    .collect());
            }
            QaReportAction::SaveDraft {
                id,
                revision,
                observation,
                description,
                include_scenario,
            } => {
                ensure!(
                    description.len() <= QA_REPORT_MAX_DESCRIPTION_BYTES,
                    "Keep the report description under 16 KiB"
                );
                ensure!(
                    !include_scenario || observation.scenario.is_some(),
                    "This report has no scenario to include"
                );
                if let Some(saved) = self.reports.get(&id) {
                    ensure!(
                        saved.observation == observation,
                        "The report's observed build and check cannot change"
                    );
                    ensure!(
                        saved.delivery == QaReportDelivery::Draft,
                        "The report is already frozen for delivery"
                    );
                    if saved.revision.checked_sub(1) == Some(revision)
                        && saved.description == description
                        && saved.include_scenario == include_scenario
                    {
                        return Ok(vec![saved.clone()]);
                    }
                    ensure!(
                        saved.revision == revision,
                        "The report changed in another window. Reopen it to continue."
                    );
                } else {
                    ensure!(revision == 0, "The report draft no longer exists");
                    ensure!(
                        !id.is_nil()
                            && !observation.session_id.is_nil()
                            && !observation.candidate_id.is_nil()
                            && !observation.attempt_id.is_nil()
                            && !observation.check_id.trim().is_empty()
                            && observation.check_id.len() <= 256
                            && !observation.check_title.trim().is_empty()
                            && observation.check_title.len() <= 4096
                            && observation
                                .scenario
                                .as_ref()
                                .is_none_or(|scenario| scenario.len() <= 512)
                            && full_sha(&observation.observed_sha),
                        "The report needs a valid attempt, check and observed build"
                    );
                    ensure!(
                        !self.reports.values().any(|saved| {
                            saved.observation.session_id == observation.session_id
                                && saved.observation.attempt_id == observation.attempt_id
                        }),
                        "This attempt already has a report. Reopen the saved report to continue."
                    );
                    if let Some(parent) = observation.follows_report {
                        let prior = self
                            .reports
                            .get(&parent)
                            .context("The original QA report is missing")?;
                        ensure!(
                            prior.observation.check_id == observation.check_id
                                && matches!(prior.delivery, QaReportDelivery::Recorded { .. }),
                            "A follow-up must link to a recorded report for the same check"
                        );
                    }
                }
                let revision = revision
                    .checked_add(1)
                    .context("QA report revision limit exceeded")?;
                self.reports
                    .entry(id)
                    .insert_entry(QaReport {
                        id,
                        project_id,
                        observation,
                        description,
                        include_scenario,
                        revision,
                        delivery: QaReportDelivery::Draft,
                        frozen_text: None,
                        repairs: Vec::new(),
                    })
                    .into_mut()
            }
            QaReportAction::DiscardDraft { id, revision } => {
                if let Some(report) = self.reports.get(&id) {
                    ensure!(
                        report.delivery == QaReportDelivery::Draft && report.revision == revision,
                        "Only the current unsent draft can be discarded"
                    );
                    before_dispatch_change(report)?;
                    self.reports.remove(&id);
                }
                return Ok(Vec::new());
            }
            QaReportAction::Send { id, revision } => {
                let report = self
                    .reports
                    .get_mut(&id)
                    .context("The QA report is missing")?;
                ensure!(
                    report.revision == revision,
                    "The report changed. Reopen it before sending."
                );
                if report.delivery == QaReportDelivery::Draft {
                    ensure!(
                        report.description.chars().any(char::is_alphanumeric),
                        "Describe what went wrong before sending"
                    );
                    before_dispatch_change(report)?;
                    report.frozen_text = Some(report.boss_text());
                    report.delivery = QaReportDelivery::CheckingDelivery;
                }
                reconcile(report, &accepted);
                report
            }
            QaReportAction::Reconcile { id } => {
                let report = self
                    .reports
                    .get_mut(&id)
                    .context("The QA report is missing")?;
                reconcile(report, &accepted);
                report
            }
            QaReportAction::LinkRepair { id, repair } => {
                let report = self
                    .reports
                    .get_mut(&id)
                    .context("The QA report is missing")?;
                reconcile(report, &accepted);
                ensure!(
                    matches!(report.delivery, QaReportDelivery::Recorded { .. })
                        && full_sha(&repair.landed_sha)
                        && repair.landed_sha != report.observation.observed_sha
                        && repair.check_id == report.observation.check_id
                        && repair.retest_check_version > report.observation.check_version,
                    "The repair must link a recorded report to a newer build and its retest"
                );
                if !report.repairs.contains(&repair) {
                    report.repairs.push(repair);
                }
                report
            }
        };
        Ok(vec![report.clone()])
    }
}

fn reconcile(report: &mut QaReport, accepted: impl FnOnce(&QaReport) -> bool) {
    if report.delivery == QaReportDelivery::CheckingDelivery && accepted(report) {
        report.delivery = QaReportDelivery::Recorded {
            message_id: report.id,
        };
    }
}

fn full_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use waku_protocol::{
        boss_chat::{Prompt, Routing},
        model::{Message, MessageRole},
        qa_reports::{QaReportObservation, QaReportRepair},
    };

    fn report_action(
        boss: &BossService,
        project: Uuid,
        action: QaReportAction,
    ) -> Result<Vec<QaReport>> {
        boss.qa_report_action(project, action, |_| Ok(()))
    }

    #[test]
    fn guided_qa_report_recovers_draft_and_deduplicates_after_acceptance() -> Result<()> {
        let project = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("goddard-qa-report-{project}"));
        let database = root.join("boss.sqlite");
        let boss = BossService::open_database(root.clone(), database.clone())?;
        let boss_session = Uuid::new_v4();
        boss.set_session_id(boss_session)?;
        let original_sha = "1".repeat(40);
        let observation = QaReportObservation {
            session_id: Uuid::new_v4(),
            candidate_id: Uuid::new_v4(),
            attempt_id: Uuid::new_v4(),
            check_id: "check-1".into(),
            check_version: 1,
            check_title: "Pin Atlas".into(),
            observed_sha: original_sha.clone(),
            scenario: Some("private-scenario".into()),
            follows_report: None,
        };
        let draft = QaReport::draft(project, observation.clone());
        let save = QaReportAction::SaveDraft {
            id: draft.id,
            revision: 0,
            observation,
            description: "Atlas stays in second place.".into(),
            include_scenario: false,
        };
        let saved = report_action(&boss, project, save.clone())?;
        assert_eq!(report_action(&boss, project, save.clone())?, saved);
        let mut rebound = draft.observation.clone();
        rebound.observed_sha = "9".repeat(40);
        assert!(
            report_action(
                &boss,
                project,
                QaReportAction::SaveDraft {
                    id: draft.id,
                    revision: saved[0].revision,
                    observation: rebound,
                    description: saved[0].description.clone(),
                    include_scenario: false,
                }
            )
            .is_err()
        );
        assert!(boss.document().chat_prompts.is_empty());
        drop(boss);

        let boss = BossService::open_database(root.clone(), database.clone())?;
        assert_eq!(report_action(&boss, project, QaReportAction::List)?, saved);
        assert!(report_action(&boss, Uuid::nil(), QaReportAction::List)?.is_empty());
        let send = QaReportAction::Send {
            id: draft.id,
            revision: saved[0].revision,
        };
        assert!(
            boss.qa_report_action(project, send.clone(), |_| {
                anyhow::bail!("The original attempt is no longer active")
            })
            .is_err()
        );
        assert_eq!(report_action(&boss, project, QaReportAction::List)?, saved);
        let frozen = report_action(&boss, project, send.clone())?.remove(0);
        assert_eq!(frozen.delivery, QaReportDelivery::CheckingDelivery);
        assert_eq!(
            report_action(&boss, project, send.clone())?,
            [frozen.clone()]
        );
        assert!(report_action(&boss, project, save.clone()).is_err());
        assert!(
            report_action(
                &boss,
                project,
                QaReportAction::DiscardDraft {
                    id: draft.id,
                    revision: frozen.revision,
                }
            )
            .is_err()
        );

        let prompt = Prompt {
            id: draft.id,
            text: frozen.boss_text(),
            submitted_at: 42,
            project_id: Some(project),
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        };
        assert!(!prompt.text.contains("private-scenario"));
        let mut message = Message::new(MessageRole::User, prompt.text.clone());
        message.id = draft.id;
        // Simulate an accepted message whose RPC response was lost.
        boss.accept_chat_submission(prompt.clone(), boss_session, message.clone())?;
        drop(boss);

        let boss = BossService::open_database(root.clone(), database)?;
        let recorded = report_action(&boss, project, QaReportAction::List)?.remove(0);
        assert_eq!(
            recorded.delivery,
            QaReportDelivery::Recorded {
                message_id: draft.id
            }
        );
        assert_eq!(report_action(&boss, project, send)?, [recorded]);
        boss.accept_chat_submission(prompt, boss_session, message)?;
        assert_eq!(boss.document().chat_appearances.len(), 1);

        let repair = QaReportRepair {
            check_id: "check-1".into(),
            landed_sha: "2".repeat(40),
            retest_check_version: 2,
        };
        let link = QaReportAction::LinkRepair {
            id: draft.id,
            repair: repair.clone(),
        };
        report_action(&boss, project, link.clone())?;
        let linked = report_action(&boss, project, link)?.remove(0);
        assert_eq!(linked.repairs, [repair]);
        assert_eq!(linked.observation.observed_sha, original_sha);
        assert_eq!(linked.description, frozen.description);

        let mut retest = linked.observation;
        retest.attempt_id = Uuid::new_v4();
        retest.observed_sha = "2".repeat(40);
        retest.check_version = 2;
        retest.follows_report = Some(draft.id);
        let follow_up = report_action(
            &boss,
            project,
            QaReportAction::SaveDraft {
                id: Uuid::new_v4(),
                revision: 0,
                observation: retest,
                description: "Atlas still stays in second place.".into(),
                include_scenario: false,
            },
        )?
        .remove(0);
        assert_eq!(follow_up.observation.follows_report, Some(draft.id));
        assert_eq!(follow_up.delivery, QaReportDelivery::Draft);
        drop(boss);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
