//! Durable Guided QA report records. Verdicts are owned by the QA review.
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

pub const QA_REPORT_MAX_DESCRIPTION_BYTES: usize = 16_384;
pub const QA_REPORT_MAX_MEDIA_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QaReportMediaKind {
    Screenshot,
    Recording,
}

impl QaReportMediaKind {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Screenshot => "QA screenshot.png",
            Self::Recording => "QA recording.gif",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QaReportMedia {
    pub kind: QaReportMediaKind,
    pub attachment: crate::model::MessageAttachment,
    pub expires_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaReportObservation {
    pub session_id: Uuid,
    pub candidate_id: Uuid,
    pub attempt_id: Uuid,
    pub check_id: String,
    pub check_version: u64,
    pub check_title: String,
    pub observed_sha: String,
    pub scenario: Option<String>,
    /// Earlier report on this check when the attempt is a retest.
    pub follows_report: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaReportRepair {
    pub check_id: String,
    pub landed_sha: String,
    pub retest_check_version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QaReportDelivery {
    Draft,
    CheckingDelivery,
    Recorded { message_id: Uuid },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QaReport {
    pub id: Uuid,
    pub project_id: Uuid,
    pub observation: QaReportObservation,
    pub description: String,
    pub include_scenario: bool,
    /// Compare-and-swap revision for draft edits. Zero means the draft is new.
    pub revision: u32,
    pub delivery: QaReportDelivery,
    /// The exact Boss Chat payload committed before the first dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub frozen_text: Option<String>,
    /// Each definitive rejection replaces the verdict claim identity. The
    /// report ID remains the Boss Chat idempotency key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rejected_delivery_id: Option<Uuid>,
    #[serde(default)]
    pub media: Vec<QaReportMedia>,
    pub repairs: Vec<QaReportRepair>,
}

impl QaReport {
    pub fn draft(project_id: Uuid, observation: QaReportObservation) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_id,
            observation,
            description: String::new(),
            include_scenario: false,
            revision: 0,
            delivery: QaReportDelivery::Draft,
            frozen_text: None,
            delivery_id: None,
            rejected_delivery_id: None,
            media: Vec::new(),
            repairs: Vec::new(),
        }
    }

    pub fn attachments(&self) -> Vec<crate::model::MessageAttachment> {
        self.media
            .iter()
            .map(|media| media.attachment.clone())
            .collect()
    }

    pub fn dispatch_id(&self) -> Uuid {
        self.delivery_id.unwrap_or(self.id)
    }

    /// Text used for dispatch and for matching an acceptance receipt.
    pub fn boss_text(&self) -> String {
        if let Some(text) = &self.frozen_text {
            return text.clone();
        }
        let observed = &self.observation;
        let mut text = format!(
            "Guided QA issue {} for project {}\nQA session {} · Attempt {}\nCheck {} (version {})\n{}\nObserved build {}",
            self.id,
            self.project_id,
            observed.session_id,
            observed.attempt_id,
            observed.check_id,
            observed.check_version,
            observed.check_title,
            observed.observed_sha,
        );
        if let Some(scenario) = observed
            .scenario
            .as_deref()
            .filter(|_| self.include_scenario)
        {
            text.push_str(&format!("\nScenario {scenario}"));
        }
        if let Some(parent) = observed.follows_report {
            text.push_str(&format!("\nRetest of report {parent}"));
        }
        text.push_str("\n\n");
        text.push_str(self.description.trim());
        text.push_str(
            "\n\nLink a repair with `goddard-agent qa retest ID --report REPORT_ID` using the check and report IDs above.",
        );
        text
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum QaReportAction {
    List,
    SaveDraft {
        id: Uuid,
        revision: u32,
        observation: QaReportObservation,
        description: String,
        include_scenario: bool,
    },
    CaptureTarget {
        observation: QaReportObservation,
    },
    PutMedia {
        id: Uuid,
        revision: u32,
        kind: QaReportMediaKind,
        data_base64: String,
    },
    DropMedia {
        id: Uuid,
        revision: u32,
        kind: QaReportMediaKind,
    },
    DiscardDraft {
        id: Uuid,
        revision: u32,
    },
    Send {
        id: Uuid,
        revision: u32,
    },
    Reconcile {
        id: Uuid,
        /// Fence out a delayed Send request if this revision is still a draft.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        abandon_unsent_revision: Option<u32>,
    },
    /// Supply only after the QA refresh verifies a linked repair in the
    /// candidate history. This records a retest request, never a pass.
    LinkRepair {
        id: Uuid,
        repair: QaReportRepair,
    },
}
