//! Daemon-owned Guided QA reviews. Call from authenticated, off-frame workers.
//! The store does not register a transport route or modify Git refs.
mod manifest;
pub(crate) mod prepared;
mod state;

pub use manifest::{CheckMetadata, PreparedReview};
pub use waku_protocol::guided_qa::*;

use anyhow::{Context as _, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use state::Record;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const SCHEMA_VERSION: u32 = 1;

pub struct ReviewStore {
    directory: PathBuf,
    epoch: Uuid,
}

/// These observations come from daemon-owned target, report, and checkout
/// adapters. Never dispatch this type directly from a client request.
pub enum ReviewObservation {
    TargetReady(ReadyReceipt),
    TargetLost {
        attempt: AttemptKey,
        target_id: Uuid,
    },
    PreparationFailed {
        attempt: AttemptKey,
        target_id: Uuid,
        reason: String,
    },
    IssueGuidance {
        attempt: AttemptKey,
        expires_at_ms: i64,
    },
    RevokeGuidance {
        attempt: AttemptKey,
        lease_id: Uuid,
    },
    AbandonAttempt {
        attempt: AttemptKey,
    },
    BeginReportDelivery {
        attempt: AttemptKey,
        report_id: Uuid,
        delivery_id: Uuid,
    },
    ReportRecorded {
        report_id: Uuid,
        delivery_id: Uuid,
        boss_message_id: Uuid,
    },
    /// Only a definite failure releases the verdict lock. A timeout leaves
    /// the delivery in flight for report-ID reconciliation.
    ReportNotDelivered {
        report_id: Uuid,
        delivery_id: Uuid,
    },
    CheckoutLost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromotionSettlement {
    VerifiedDelivered,
    DefinitelyNotDelivered,
}

#[derive(Deserialize, Serialize)]
struct StoredReview {
    version: u32,
    record: Record,
}

impl ReviewStore {
    /// Construct once per daemon lifecycle. A new epoch requires revalidating
    /// saved checkouts and invalidates pre-restart target receipts and guidance.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            directory: data_dir.join("guided-qa"),
            epoch: Uuid::new_v4(),
        }
    }

    /// Create the review after isolated checkout preparation. The same
    /// project/session/reviewer and manifest can retry a lost response.
    /// Each project has at most one review that has not been delivered.
    pub fn create(
        &self,
        identity: ReviewIdentity,
        prepared: PreparedReview,
    ) -> anyhow::Result<ReviewSnapshot> {
        ensure!(
            !identity.project_id.is_nil()
                && !identity.session_id.is_nil()
                && !identity.reviewer_id.is_nil(),
            "Guided QA requires a project, session, and authenticated reviewer"
        );
        let mut connection = self.open()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(mut existing) = Self::load(&tx, identity.project_id)? {
            if existing.identity == identity {
                ensure!(
                    existing.candidate.manifest_fingerprint
                        == prepared.candidate.manifest_fingerprint,
                    "This review already exists; use Guided QA Refresh"
                );
                self.reconcile(&tx, &mut existing, clock_ms())?;
                let snapshot = existing.snapshot(self.epoch);
                tx.commit()?;
                return Ok(snapshot);
            }
            ensure!(
                existing.identity.reviewer_id == identity.reviewer_id
                    && existing
                        .promotion
                        .as_ref()
                        .is_some_and(|promotion| promotion.delivered),
                "This project already has a Guided QA review"
            );
            ensure!(
                existing.candidate.revision.candidate_sha == prepared.candidate.revision.ready_base,
                "Next review does not follow the delivered revision"
            );
            move_to_history(&tx, &existing.identity)?;
        }
        let record = Record::new(identity, prepared, self.epoch);
        Self::save(&tx, &record)?;
        tx.commit()?;
        Ok(record.snapshot(self.epoch))
    }

    /// Restores saved data without launching an attempt. Reads persist any
    /// due Undo finalization before returning; poll at the reported deadline.
    pub fn snapshot(
        &self,
        project_id: Uuid,
        reviewer_id: Uuid,
    ) -> anyhow::Result<Option<ReviewSnapshot>> {
        if !self.directory.join("reviews.sqlite3").try_exists()? {
            return Ok(None);
        }
        let mut connection = self.open()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let snapshot = if let Some(mut record) = Self::load(&tx, project_id)? {
            ensure!(
                record.identity.reviewer_id == reviewer_id,
                "Guided QA review belongs to another reviewer"
            );
            self.reconcile(&tx, &mut record, clock_ms())?;
            Some(record.snapshot(self.epoch))
        } else {
            None
        };
        tx.commit()?;
        Ok(snapshot)
    }

    pub fn apply(
        &self,
        project_id: Uuid,
        reviewer_id: Uuid,
        request: ReviewRequest,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.apply_at(project_id, reviewer_id, request, None)
    }

    fn apply_at(
        &self,
        project_id: Uuid,
        reviewer_id: Uuid,
        request: ReviewRequest,
        test_time: Option<i64>,
    ) -> anyhow::Result<ReviewSnapshot> {
        ensure!(
            !request.operation_id.is_nil(),
            "Missing Guided QA operation identity"
        );
        self.transact(project_id, test_time, |record, now| {
            ensure!(
                record.identity.reviewer_id == reviewer_id,
                "Guided QA review belongs to another reviewer"
            );
            ensure!(
                record.identity.session_id == request.session_id
                    && record.candidate.id == request.candidate_id,
                "Guided QA session or candidate changed"
            );
            if let Some(last) = &record.last_request
                && last.operation_id == request.operation_id
            {
                ensure!(last == &request, "Conflicting Guided QA operation identity");
                return Ok(false);
            }
            ensure!(
                record.generation == request.generation,
                "Guided QA state changed; load the current review"
            );
            record.apply(&request.action, now, self.epoch)?;
            record.last_request = Some(request);
            Ok(true)
        })
    }

    pub fn observe(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        observation: ReviewObservation,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.transact(identity.project_id, None, |record, now| {
            check_candidate(record, identity, candidate_id)?;
            match observation {
                ReviewObservation::TargetReady(receipt) => {
                    record.ready(receipt, now, self.epoch)?
                }
                ReviewObservation::TargetLost { attempt, target_id } => {
                    record.target_lost(&attempt, target_id)?
                }
                ReviewObservation::PreparationFailed {
                    attempt,
                    target_id,
                    reason,
                } => record.setup_failed(&attempt, target_id, reason)?,
                ReviewObservation::IssueGuidance {
                    attempt,
                    expires_at_ms,
                } => record.issue_guidance(&attempt, expires_at_ms, now, self.epoch)?,
                ReviewObservation::RevokeGuidance { attempt, lease_id } => {
                    record.revoke_guidance(&attempt, lease_id)?
                }
                ReviewObservation::AbandonAttempt { attempt } => {
                    record.abandon_attempt(&attempt)?
                }
                ReviewObservation::BeginReportDelivery {
                    attempt,
                    report_id,
                    delivery_id,
                } => {
                    return record.begin_delivery(&attempt, report_id, delivery_id);
                }
                ReviewObservation::ReportRecorded {
                    report_id,
                    delivery_id,
                    boss_message_id,
                } => {
                    return record.finish_delivery(report_id, delivery_id, Some(boss_message_id));
                }
                ReviewObservation::ReportNotDelivered {
                    report_id,
                    delivery_id,
                } => {
                    return record.finish_delivery(report_id, delivery_id, None);
                }
                ReviewObservation::CheckoutLost => record.invalidate_context(),
            }
            Ok(true)
        })
    }

    /// Revalidate on restore, including safe recreation at the original SHA.
    /// A changed manifest/destination requires refresh. A different path
    /// invalidates the attempt's live target context even at the same SHA.
    pub fn revalidate(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        prepared: PreparedReview,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.transact(identity.project_id, None, |record, _| {
            check_candidate(record, identity, candidate_id)?;
            record.revalidate(prepared, self.epoch)
        })
    }

    /// Install a fresh verified snapshot with one CAS write. Preparation can
    /// fail upstream without replacing the old review or its verdicts.
    pub fn refresh(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        generation: u64,
        prepared: PreparedReview,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.transact(identity.project_id, None, |record, _| {
            check_candidate(record, identity, candidate_id)?;
            ensure!(
                record.generation == generation,
                "Guided QA state changed while preparing refresh"
            );
            record.refresh(prepared, self.epoch)?;
            Ok(true)
        })
    }

    /// Freeze eligibility for an exact human-reviewed candidate and generation.
    /// The promotion adapter independently authorizes the reviewer, confirms
    /// current Git/target/build evidence, and persists/executes its Git journal.
    /// On interruption, reconcile the same operation ID before releasing it.
    pub fn claim_promotion(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        generation: u64,
        operation_id: Uuid,
    ) -> anyhow::Result<ReviewSnapshot> {
        ensure!(
            !operation_id.is_nil(),
            "Missing Guided QA promotion identity"
        );
        self.transact(identity.project_id, None, |record, _| {
            check_candidate(record, identity, candidate_id)?;
            if let Some(promotion) = &record.promotion {
                ensure!(
                    promotion.operation_id == operation_id,
                    "A different operation already owns this QA promotion"
                );
                return Ok(false);
            }
            ensure!(
                record.generation == generation,
                "Review the current Guided QA results before promoting"
            );
            ensure!(
                record.snapshot(self.epoch).promotion_blockers.is_empty(),
                "Guided QA requirements remain unresolved"
            );
            record.promotion = Some(PromotionClaim {
                operation_id,
                delivered: false,
            });
            Ok(true)
        })
    }

    pub fn settle_promotion(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        operation_id: Uuid,
        settlement: PromotionSettlement,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.transact(identity.project_id, None, |record, _| {
            check_candidate(record, identity, candidate_id)?;
            let promotion = record
                .promotion
                .as_mut()
                .filter(|promotion| promotion.operation_id == operation_id)
                .context("Guided QA promotion operation changed")?;
            if promotion.delivered {
                ensure!(
                    settlement == PromotionSettlement::VerifiedDelivered,
                    "Verified delivery cannot be reversed"
                );
                return Ok(false);
            }
            match settlement {
                PromotionSettlement::VerifiedDelivered => promotion.delivered = true,
                PromotionSettlement::DefinitelyNotDelivered => record.promotion = None,
            }
            Ok(true)
        })
    }

    /// End an explicitly confirmed session while retaining its evidence.
    /// The controller must quiesce target processes and handle unsent drafts
    /// and checkout cleanup independently. Unknown deliveries stay locked.
    pub fn archive(
        &self,
        identity: &ReviewIdentity,
        candidate_id: Uuid,
        generation: u64,
    ) -> anyhow::Result<()> {
        let mut connection = self.open()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut record =
            Self::load(&tx, identity.project_id)?.context("No saved Guided QA review")?;
        check_candidate(&record, identity, candidate_id)?;
        if self.reconcile(&tx, &mut record, clock_ms())? {
            tx.commit()?;
            bail!("Guided QA state changed; load the current review");
        }
        ensure!(
            record.generation == generation,
            "Guided QA state changed; load the current review"
        );
        let snapshot = record.snapshot(self.epoch);
        ensure!(
            !snapshot.promotion_blockers.iter().any(|blocker| matches!(
                blocker,
                ReviewBlocker::UndoPending
                    | ReviewBlocker::ReportDeliveryPending
                    | ReviewBlocker::PromotionPending
            )),
            "Reconcile this Guided QA operation before ending the session"
        );
        ensure!(
            snapshot
                .attempt
                .as_ref()
                .is_none_or(|attempt| attempt.phase == AttemptPhase::Paused),
            "Pause the QA target before ending the session"
        );
        move_to_history(&tx, identity)?;
        tx.execute(
            "DELETE FROM qa_reviews WHERE project_id = ?1",
            [identity.project_id.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn transact(
        &self,
        project_id: Uuid,
        test_time: Option<i64>,
        mutation: impl FnOnce(&mut Record, i64) -> anyhow::Result<bool>,
    ) -> anyhow::Result<ReviewSnapshot> {
        let mut connection = self.open()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut record = Self::load(&tx, project_id)?.context("No saved Guided QA review")?;
        let now = test_time.unwrap_or_else(clock_ms);
        let reconciled = self.reconcile(&tx, &mut record, now)?;
        match mutation(&mut record, now) {
            Ok(true) => {
                record.generation += 1;
                Self::save(&tx, &record)?;
            }
            Ok(false) => {}
            Err(error) => {
                if reconciled {
                    // A refused delayed command must not roll back persisted
                    // Undo expiry or daemon restart reconciliation.
                    tx.commit()?;
                }
                return Err(error);
            }
        }
        tx.commit()?;
        Ok(record.snapshot(self.epoch))
    }

    fn reconcile(
        &self,
        tx: &Transaction<'_>,
        record: &mut Record,
        now: i64,
    ) -> anyhow::Result<bool> {
        if !record.reconcile(now, self.epoch)? {
            return Ok(false);
        }
        record.generation += 1;
        Self::save(tx, record)?;
        Ok(true)
    }

    fn open(&self) -> anyhow::Result<Connection> {
        crate::fs_ext::create_private_dir_all(&self.directory)?;
        let connection = Connection::open(self.directory.join("reviews.sqlite3"))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS qa_reviews (
                project_id TEXT PRIMARY KEY, review BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS qa_review_history (
                session_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, review BLOB NOT NULL
             );",
        )?;
        Ok(connection)
    }

    fn load(tx: &Transaction<'_>, project_id: Uuid) -> anyhow::Result<Option<Record>> {
        let bytes: Option<Vec<u8>> = tx
            .query_row(
                "SELECT review FROM qa_reviews WHERE project_id = ?1",
                [project_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        bytes
            .map(|bytes| {
                #[derive(Deserialize)]
                struct Version {
                    version: u32,
                }
                let header: Version = serde_json::from_slice(&bytes)
                    .context("Cannot read Guided QA review schema")?;
                ensure!(
                    header.version == SCHEMA_VERSION,
                    "Unsupported Guided QA review version {}",
                    header.version
                );
                let stored: StoredReview = serde_json::from_slice(&bytes)
                    .context("Cannot read Guided QA review; keep the record for recovery")?;
                ensure!(
                    stored.record.identity.project_id == project_id,
                    "Saved Guided QA project identity changed"
                );
                Ok(stored.record)
            })
            .transpose()
    }

    fn save(tx: &Transaction<'_>, record: &Record) -> anyhow::Result<()> {
        #[derive(Serialize)]
        struct WriteReview<'a> {
            version: u32,
            record: &'a Record,
        }
        let encoded = serde_json::to_vec(&WriteReview {
            version: SCHEMA_VERSION,
            record,
        })?;
        tx.execute(
            "INSERT INTO qa_reviews (project_id, review) VALUES (?1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET review = excluded.review",
            (record.identity.project_id.to_string(), encoded),
        )?;
        Ok(())
    }
}

fn move_to_history(tx: &Transaction<'_>, identity: &ReviewIdentity) -> anyhow::Result<()> {
    tx.execute(
        "INSERT INTO qa_review_history(session_id, project_id, review)
         SELECT ?1, project_id, review FROM qa_reviews WHERE project_id = ?2",
        [
            identity.session_id.to_string(),
            identity.project_id.to_string(),
        ],
    )?;
    Ok(())
}

fn check_candidate(
    record: &Record,
    identity: &ReviewIdentity,
    candidate_id: Uuid,
) -> anyhow::Result<()> {
    ensure!(
        &record.identity == identity && record.candidate.id == candidate_id,
        "Guided QA reviewer, session, or candidate changed"
    );
    Ok(())
}

fn clock_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(all(test, unix))]
mod host_tests;
