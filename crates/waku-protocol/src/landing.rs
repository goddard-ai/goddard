//! Observable, daemon-owned repository landing jobs.
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::git::{LandOutcome, PullStrategy};

/// A commit recorded when an employee submission advanced the QA branch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubmittedCommit {
    pub project_id: Uuid,
    pub project_name: String,
    pub workspace: std::path::PathBuf,
    /// Present when the submitting task is still available on this daemon.
    pub task_id: Option<Uuid>,
    pub submitted_at: u64,
    pub sha: String,
    pub subject: String,
    pub body: String,
    pub additions: u64,
    pub deletions: u64,
    pub web_url: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LandingKind {
    Land,
    Submit,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LandingState {
    Queued,
    Running,
    Canceled,
    Finished,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LandingResult {
    Land {
        outcome: LandOutcome,
    },
    Submitted {
        sha: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backup: Option<MergeSubmitBackupOutcome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cleanup_warning: Option<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeSubmitBackupRemote {
    pub name: String,
    pub destination: String,
    /// Identifies the effective push URL without sending credentials over the wire.
    pub fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeSubmitBackupTarget {
    pub qa_branch: String,
    pub remote: MergeSubmitBackupRemote,
    pub branch: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeSubmitBackupAttempt {
    pub sha: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeSubmitBackupState {
    pub target: MergeSubmitBackupTarget,
    pub last_backed_up: Option<String>,
    pub pending: Option<MergeSubmitBackupAttempt>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeSubmitBackupProject {
    pub qa_branch: String,
    pub remotes: Vec<MergeSubmitBackupRemote>,
    pub state: Option<MergeSubmitBackupState>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MergeSubmitBackupOutcome {
    Pushed {
        remote: String,
        branch: String,
    },
    Failed {
        remote: String,
        branch: String,
        error: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LandingJob {
    pub id: Uuid,
    pub sequence: u64,
    pub queue_id: Uuid,
    pub task_id: Option<Uuid>,
    pub cwd: String,
    pub kind: LandingKind,
    pub base: Option<String>,
    pub strategy: PullStrategy,
    pub state: LandingState,
    /// One-based among waiting jobs; the active job is excluded.
    pub position: Option<u32>,
    pub result: Option<LandingResult>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LandingQueueSnapshot {
    pub epoch: Uuid,
    pub queue_id: Uuid,
    pub revision: u64,
    /// Includes recent terminal jobs so returning clients can reconcile.
    pub jobs: Vec<LandingJob>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CancelLandingOutcome {
    Canceled,
    AlreadyRunning,
    AlreadyFinished,
    NotFound,
}
