use super::{BossService, atomic_write};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io};
use uuid::Uuid;
use waku_base::attachments::AttachmentStore;
use waku_protocol::qa_reports::{
    QA_REPORT_MAX_DESCRIPTION_BYTES, QA_REPORT_MAX_MEDIA_BYTES, QaReport, QaReportAction,
    QaReportDelivery, QaReportMedia,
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
        self.write_qa_reports(project_id, action, before_dispatch_change, None, None)
    }

    pub fn qa_report_action_with_media(
        &self,
        project_id: Uuid,
        action: QaReportAction,
        attachments: &AttachmentStore,
        before_dispatch_change: impl FnOnce(&QaReport) -> Result<()>,
    ) -> Result<Vec<QaReport>> {
        self.write_qa_reports(
            project_id,
            action,
            before_dispatch_change,
            None,
            Some(attachments),
        )
    }

    /// Internal only. The caller must have proof the first dispatch was
    /// rejected before writing a Boss Chat acceptance receipt.
    pub fn reject_qa_report_delivery(
        &self,
        project_id: Uuid,
        id: Uuid,
        revision: u32,
    ) -> Result<Vec<QaReport>> {
        self.write_qa_reports(
            project_id,
            QaReportAction::Reconcile {
                id,
                abandon_unsent_revision: None,
            },
            |_| Ok(()),
            Some(revision),
            None,
        )
    }

    /// Serialize concurrent sends of the same project across daemon hosts.
    pub fn qa_report_send_guard(&self, project: Uuid) -> Result<fs::File> {
        lock_report_file(&self.qa_report_root()?.join(format!("{project}.send.lock")))
    }

    /// Run off the UI/startup path. Scope comes from the journal names so
    /// removed projects also lose expired draft media.
    pub fn sweep_qa_report_media(&self, attachments: &AttachmentStore) -> Result<()> {
        let root = self.root.join("qa-reports");
        if !root.try_exists()? {
            return Ok(());
        }
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            let Some(project) = path
                .file_stem()
                .and_then(|name| name.to_str())
                .and_then(|name| Uuid::parse_str(name).ok())
            else {
                continue;
            };
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
                && let Err(error) = self.qa_report_action_with_media(
                    project,
                    QaReportAction::List,
                    attachments,
                    |_| Ok(()),
                )
            {
                eprintln!("could not expire Guided QA draft media for project {project}: {error}");
            }
        }
        Ok(())
    }

    fn qa_report_root(&self) -> Result<std::path::PathBuf> {
        let root = self.root.join("qa-reports");
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&root)?;
        Ok(root)
    }

    fn write_qa_reports(
        &self,
        project_id: Uuid,
        action: QaReportAction,
        before_dispatch_change: impl FnOnce(&QaReport) -> Result<()>,
        rejected_revision: Option<u32>,
        attachments: Option<&AttachmentStore>,
    ) -> Result<Vec<QaReport>> {
        let root = self.qa_report_root()?;
        let _lock = lock_report_file(&root.join(format!("{project_id}.lock")))?;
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
        let now = waku_protocol::model::unix_time();
        if matches!(
            action,
            QaReportAction::List | QaReportAction::Reconcile { .. }
        ) {
            for report in journal.reports.values_mut() {
                if report.delivery == QaReportDelivery::Draft
                    && report.media.iter().any(|media| media.expires_at <= now)
                {
                    report.media.retain(|media| media.expires_at > now);
                    report.revision = report
                        .revision
                        .checked_add(1)
                        .context("Report revision limit reached")?;
                }
            }
        }
        let mut reports = journal.apply(
            project_id,
            action,
            before_dispatch_change,
            attachments,
            |report| {
                self.accepted_chat_submission(report.id)
                    .is_some_and(|saved| {
                        saved.message.content == report.boss_text()
                            && saved.message.attachments == report.attachments()
                            && saved.message.atoms.is_empty()
                    })
            },
        )?;
        if let Some(revision) = rejected_revision
            && let Some(report) = reports.first_mut()
            && report.delivery == QaReportDelivery::CheckingDelivery
            && report.revision == revision
        {
            report.delivery = QaReportDelivery::Draft;
            report.frozen_text = None;
            invalidate_dispatch(report)?;
            journal.reports.insert(report.id, report.clone());
        }
        let bytes = serde_json::to_vec(&journal)?;
        if prior.as_deref() != Some(bytes.as_slice())
            && (prior.is_some() || !journal.reports.is_empty())
        {
            atomic_write(&path, &bytes)?;
            #[cfg(unix)]
            fs::File::open(&root)?.sync_all()?;
        }
        if let Some(attachments) = attachments {
            let live = journal
                .reports
                .values()
                .flat_map(|report| {
                    report
                        .media
                        .iter()
                        .filter_map(|media| media.attachment.blob_reference.clone())
                })
                .collect();
            if let Err(error) = attachments.retain_qa_media(project_id, &live) {
                eprintln!("could not reclaim expired Guided QA media: {error}");
            }
        }
        Ok(reports)
    }
}

fn lock_report_file(path: &std::path::Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    file.lock()?;
    Ok(file)
}

impl Journal {
    fn apply(
        &mut self,
        project_id: Uuid,
        action: QaReportAction,
        before_dispatch_change: impl FnOnce(&QaReport) -> Result<()>,
        attachments: Option<&AttachmentStore>,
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
                if let Some(saved) = self.reports.get_mut(&id) {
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
                    saved.revision = revision
                        .checked_add(1)
                        .context("Report revision limit reached")?;
                    saved.description = description;
                    saved.include_scenario = include_scenario;
                    return Ok(vec![saved.clone()]);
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
                        delivery_id: None,
                        rejected_delivery_id: None,
                        media: Vec::new(),
                        repairs: Vec::new(),
                    })
                    .into_mut()
            }
            QaReportAction::CaptureTarget { .. } => {
                anyhow::bail!("Capture requires a live Guided QA target")
            }
            QaReportAction::PutMedia {
                id,
                revision,
                kind,
                data_base64,
            } => {
                let report = self.edit_media(id, revision)?;
                ensure!(
                    data_base64.len() <= QA_REPORT_MAX_MEDIA_BYTES.div_ceil(3) * 4,
                    "The reviewed attachment exceeds the report media size limit"
                );
                let stored = attachments
                    .context("Report media storage is unavailable")?
                    .import_qa_media(project_id, kind.file_name(), data_base64)?;
                report.media.retain(|media| media.kind != kind);
                report.media.push(QaReportMedia {
                    kind,
                    attachment: waku_protocol::model::MessageAttachment {
                        mention: stored.path.to_string_lossy().into_owned(),
                        path: stored.path,
                        name: stored.name,
                        is_dir: false,
                        is_image: true,
                        blob_reference: Some(stored.reference),
                        pasted_text_preview: None,
                        session_id: None,
                    },
                    expires_at: waku_protocol::model::unix_time() + 7 * 24 * 60 * 60,
                });
                report
            }
            QaReportAction::DropMedia { id, revision, kind } => {
                let report = self.edit_media(id, revision)?;
                report.media.retain(|media| media.kind != kind);
                report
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
                    ensure!(
                        report
                            .media
                            .iter()
                            .all(|media| media.expires_at > waku_protocol::model::unix_time()),
                        "Reviewed report media expired. Check delivery to reload the draft."
                    );
                    before_dispatch_change(report)?;
                    report.frozen_text = Some(report.boss_text());
                    report.delivery = QaReportDelivery::CheckingDelivery;
                }
                reconcile(report, &accepted);
                report
            }
            QaReportAction::Reconcile {
                id,
                abandon_unsent_revision,
            } => {
                let report = self
                    .reports
                    .get_mut(&id)
                    .context("The QA report is missing")?;
                reconcile(report, &accepted);
                if report.delivery == QaReportDelivery::Draft
                    && Some(report.revision) == abandon_unsent_revision
                {
                    invalidate_dispatch(report)?;
                }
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

    fn edit_media(&mut self, id: Uuid, revision: u32) -> Result<&mut QaReport> {
        let report = self
            .reports
            .get_mut(&id)
            .context("Save the QA report draft first")?;
        ensure!(
            report.delivery == QaReportDelivery::Draft && report.revision == revision,
            "Only the current editable draft can change its attachment"
        );
        report.revision = revision
            .checked_add(1)
            .context("Report revision limit reached")?;
        Ok(report)
    }
}

/// A draft or proven rejection has never crossed acceptance for this payload.
/// A new verdict claim must survive subsequent text changes to the draft.
fn invalidate_dispatch(report: &mut QaReport) -> Result<()> {
    report.revision = report
        .revision
        .checked_add(1)
        .context("Report revision limit reached")?;
    report.rejected_delivery_id = Some(report.dispatch_id());
    report.delivery_id = Some(Uuid::new_v4());
    Ok(())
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
        let attachments = AttachmentStore::new(root.join("attachments"));
        let saved = boss.qa_report_action_with_media(
            project,
            QaReportAction::PutMedia {
                id: draft.id,
                revision: saved[0].revision,
                kind: waku_protocol::qa_reports::QaReportMediaKind::Recording,
                data_base64: "cmV2aWV3ZWQgY2xpcA==".into(),
            },
            &attachments,
            |_| Ok(()),
        )?;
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

        let rejected = boss
            .reject_qa_report_delivery(project, draft.id, frozen.revision)?
            .remove(0);
        assert_eq!(rejected.delivery, QaReportDelivery::Draft);
        assert_eq!(rejected.rejected_delivery_id, Some(frozen.dispatch_id()));
        assert_ne!(rejected.dispatch_id(), frozen.dispatch_id());
        assert!(report_action(&boss, project, send).is_err());
        let edited = report_action(
            &boss,
            project,
            QaReportAction::SaveDraft {
                id: draft.id,
                revision: rejected.revision,
                observation: draft.observation.clone(),
                description: "Atlas stays in second place after Pin.".into(),
                include_scenario: false,
            },
        )?
        .remove(0);
        assert_eq!(edited.media, rejected.media);
        let send = QaReportAction::Send {
            id: draft.id,
            revision: edited.revision,
        };
        let frozen = report_action(&boss, project, send.clone())?.remove(0);
        assert_eq!(frozen.dispatch_id(), rejected.dispatch_id());
        assert_eq!(frozen.description, edited.description);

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
        message.attachments = frozen.attachments();
        // Simulate an accepted message whose RPC response was lost.
        boss.accept_chat_submission(prompt.clone(), boss_session, message.clone())?;
        drop(boss);

        let boss = BossService::open_database(root.clone(), database)?;
        // A purported rejection must never reopen an accepted report.
        let recorded = boss
            .reject_qa_report_delivery(project, draft.id, frozen.revision)?
            .remove(0);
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

    #[test]
    fn reviewed_report_media_survives_reopen_and_is_reclaimed_after_removal() -> Result<()> {
        use waku_protocol::qa_reports::QaReportMediaKind;
        let project = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("goddard-qa-media-{project}"));
        let store = AttachmentStore::new(root.join("attachments"));
        let database = root.join("boss.sqlite");
        let boss_root = root.join("boss");
        let boss = BossService::open_database(boss_root.clone(), database.clone())?;
        let draft = QaReport::draft(
            project,
            QaReportObservation {
                session_id: Uuid::new_v4(),
                candidate_id: Uuid::new_v4(),
                attempt_id: Uuid::new_v4(),
                check_id: "check-1".into(),
                check_version: 1,
                check_title: "Pin Atlas".into(),
                observed_sha: "a".repeat(40),
                scenario: None,
                follows_report: None,
            },
        );
        let saved = report_action(
            &boss,
            project,
            QaReportAction::SaveDraft {
                id: draft.id,
                revision: 0,
                observation: draft.observation,
                description: "Fixture description".into(),
                include_scenario: false,
            },
        )?
        .remove(0);
        let kind = QaReportMediaKind::Screenshot;
        let reviewed = boss
            .qa_report_action_with_media(
                project,
                QaReportAction::PutMedia {
                    id: draft.id,
                    revision: saved.revision,
                    kind,
                    data_base64: "YXBwcm92ZWQgZml4dHVyZQ==".into(),
                },
                &store,
                |_| Ok(()),
            )?
            .remove(0);
        let attachment = &reviewed.media[0].attachment;
        let reference = attachment.blob_reference.as_ref().unwrap();
        assert_eq!(
            store.read_file(reference, &attachment.path)?,
            b"approved fixture"
        );
        assert!(boss.document().chat_prompts.is_empty());
        drop(boss);

        let boss = BossService::open_database(boss_root, database)?;
        assert_eq!(
            boss.qa_report_action_with_media(project, QaReportAction::List, &store, |_| Ok(()))?,
            [reviewed.clone()],
        );
        let removed = boss
            .qa_report_action_with_media(
                project,
                QaReportAction::DropMedia {
                    id: draft.id,
                    revision: reviewed.revision,
                    kind,
                },
                &store,
                |_| Ok(()),
            )?
            .remove(0);
        assert!(removed.media.is_empty());
        assert!(!attachment.path.try_exists()?);
        drop(boss);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
