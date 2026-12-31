//! Typed Guided QA review snapshots and reviewer actions.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReviewIdentity {
    pub project_id: Uuid,
    pub session_id: Uuid,
    pub reviewer_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Revision {
    pub ready_base: String,
    pub candidate_sha: String,
    pub pending_branch: String,
    pub ready_branch: String,
    pub destination: Destination,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Destination {
    Local,
    /// Opaque identity of the effective remote, without credentials.
    Origin {
        remote_identity: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Candidate {
    pub id: Uuid,
    pub revision: Revision,
    pub manifest_fingerprint: String,
    #[serde(default)]
    pub launch_fingerprint: Option<String>,
    pub checkout: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct CheckKey {
    pub id: String,
    pub version: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CheckDefinition {
    pub key: CheckKey,
    pub group: String,
    pub title: String,
    pub expected_outcome: String,
    pub setup: CheckSetup,
    pub linked_commits: Vec<String>,
    pub prerequisites: Vec<String>,
    /// Complete file coverage, including scenario and fixture setup. None is unknown.
    pub verification_paths: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CheckSetup {
    Manual,
    Scenario {
        name: String,
        version: Option<String>,
        manual_fallback: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AttemptKey {
    pub session_id: Uuid,
    pub candidate_id: Uuid,
    pub check: CheckKey,
    pub attempt_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Attempt {
    pub key: AttemptKey,
    pub target_id: Uuid,
    pub started_at_ms: i64,
    pub phase: AttemptPhase,
    pub ready: Option<ReadyReceipt>,
    pub guidance: Option<GuidanceLease>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AttemptPhase {
    Preparing,
    Guided,
    Decide,
    Paused,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReadyReceipt {
    pub attempt: AttemptKey,
    pub target_id: Uuid,
    pub observed_sha: String,
    pub setup: VerifiedSetup,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum VerifiedSetup {
    Manual,
    Scenario {
        name: String,
        version: String,
        fixture_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GuidanceLease {
    pub id: Uuid,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Pass {
    pub attempt: AttemptKey,
    pub observed_sha: String,
    pub qualifying_sha: String,
    pub reviewer_id: Uuid,
    pub decided_at_ms: i64,
    pub carried_from_sha: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ArchivedPass {
    pub pass: Pass,
    pub reason: RetestReason,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Repair {
    pub attempt: AttemptKey,
    pub observed_sha: String,
    pub report_id: Uuid,
    pub boss_message_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReportDelivery {
    /// Distinguishes dispatches of the same idempotent report.
    pub delivery_id: Uuid,
    pub attempt: AttemptKey,
    pub observed_sha: String,
    pub report_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RetestReason {
    ReviewerRequested,
    PrerequisiteChanged { id: String },
    DefinitionChanged,
    ImpactUnknownOrRelevant,
    BatchChanged,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CheckStatus {
    Ready,
    RetestRequired {
        reason: RetestReason,
    },
    Deferred {
        reason: Option<String>,
    },
    NeedsRepair {
        repair: Repair,
    },
    Blocked {
        prerequisites: Vec<String>,
    },
    SetupBlocked {
        attempt: AttemptKey,
        reason: String,
    },
    ProvisionalPass {
        attempt: AttemptKey,
        expires_at_ms: i64,
    },
    Passed {
        pass: Pass,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CheckSnapshot {
    pub definition: CheckDefinition,
    pub status: CheckStatus,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ReviewBlocker {
    VerifyCheckout,
    ActiveAttempt,
    UndoPending,
    ReportDeliveryPending,
    PromotionPending,
    AlreadyDelivered,
    RequiredChecks { ids: Vec<String> },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReviewedRevision {
    pub candidate: Candidate,
    pub checks: Vec<CheckSnapshot>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PromotionClaim {
    pub operation_id: Uuid,
    pub delivered: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReviewSnapshot {
    pub identity: ReviewIdentity,
    pub candidate: Candidate,
    pub generation: u64,
    pub checks: Vec<CheckSnapshot>,
    pub attempt: Option<Attempt>,
    pub report_delivery: Option<ReportDelivery>,
    pub reports: Vec<Repair>,
    pub verdict_history: Vec<ArchivedPass>,
    pub previous_revisions: Vec<ReviewedRevision>,
    pub promotion: Option<PromotionClaim>,
    pub promotion_blockers: Vec<ReviewBlocker>,
}

impl ReviewSnapshot {
    /// The foreground controller decides whether to auto-advance.
    pub fn next_runnable(&self) -> Option<&CheckKey> {
        if self.attempt.is_some()
            || self.promotion_blockers.iter().any(|blocker| {
                matches!(
                    blocker,
                    ReviewBlocker::VerifyCheckout
                        | ReviewBlocker::UndoPending
                        | ReviewBlocker::ReportDeliveryPending
                        | ReviewBlocker::PromotionPending
                        | ReviewBlocker::AlreadyDelivered
                )
            })
        {
            return None;
        }
        self.checks.iter().find_map(|check| {
            matches!(
                check.status,
                CheckStatus::Ready | CheckStatus::RetestRequired { .. }
            )
            .then_some(&check.definition.key)
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReviewRequest {
    pub session_id: Uuid,
    pub candidate_id: Uuid,
    pub generation: u64,
    pub operation_id: Uuid,
    pub action: ReviewAction,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ReviewAction {
    Start {
        check: CheckKey,
        target_id: Uuid,
    },
    Decide {
        attempt: AttemptKey,
    },
    Done {
        attempt: AttemptKey,
    },
    Undo {
        attempt: AttemptKey,
    },
    Pause {
        attempt: AttemptKey,
    },
    LeaveCheck {
        attempt: AttemptKey,
    },
    Resume {
        attempt: AttemptKey,
    },
    Restart {
        attempt: AttemptKey,
        target_id: Uuid,
    },
    Later {
        check: CheckKey,
        reason: Option<String>,
    },
    MakeReady {
        check: CheckKey,
    },
    Retest {
        check: CheckKey,
    },
}

/// Saved desktop checkout and the launch configuration selected by the human.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ReviewCheckout {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub checkout: crate::workspace::QaCheckout,
    pub config: crate::workspace::QaConfig,
}

/// Local human-client operations. Target and Git observations are produced by
/// the daemon and are deliberately absent from this request type.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum GuidedQaAction {
    Open,
    Poll,
    Apply(ReviewRequest),
    VerifyManual {
        attempt: AttemptKey,
        revision: String,
    },
    ShowGuidance {
        attempt: AttemptKey,
    },
    Report {
        attempt: AttemptKey,
    },
    Close,
    End,
    Refresh,
    Promote {
        operation: Uuid,
        proof: String,
    },
    RetryPromotion {
        operation: Uuid,
    },
    ReviewPromotionAgain {
        operation: Uuid,
    },
    RetryCleanup {
        operation: Uuid,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GuidedQaView {
    pub snapshot: ReviewSnapshot,
    pub checkout: crate::workspace::QaCheckout,
    pub target_url: Option<String>,
    pub instruction: Option<String>,
    pub question: Option<String>,
    pub log_path: Option<PathBuf>,
    pub manual_ready: bool,
    pub promotion_proof: Option<String>,
    pub delivery: Option<GuidedQaDelivery>,
    pub problem: Option<String>,
    pub newer_commits: bool,
    pub newer_commit_count: Option<usize>,
    pub ended: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GuidedQaDelivery {
    pub operation: Uuid,
    pub verified: bool,
    pub cleanup_pending: bool,
    pub problem: Option<String>,
    #[serde(default)]
    pub local_ready: RefObservation,
    /// Absent for local-only promotion.
    #[serde(default)]
    pub origin_ready: Option<RefObservation>,
    #[serde(default)]
    pub can_review_again: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum RefObservation {
    #[default]
    Unchecked,
    Missing,
    At(String),
}
