//! Conversation records independent of the provider sessions that handle them.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatPrompt")]
pub struct Prompt {
    pub id: Uuid,
    pub text: String,
    pub submitted_at: u64,
    pub project_id: Option<Uuid>,
    pub reply_to: Option<Uuid>,
    pub reply_appearance: Option<Uuid>,
    pub routing: Routing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename = "BossChatRouting")]
pub enum Routing {
    Pending,
    Retry { message: String },
    Routed { request_id: Uuid },
    Clarify { message: String },
    Classified { request_id: Uuid, intent: Intent },
}

impl Routing {
    pub fn request_id(&self) -> Option<Uuid> {
        match self {
            Self::Routed { request_id } | Self::Classified { request_id, .. } => Some(*request_id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatIntent")]
pub enum Intent {
    Request,
    Question,
    FollowUp,
    Status,
    Decision,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatRequest")]
pub struct Request {
    // The originating prompt ID also names the provisional request.
    pub id: Uuid,
    pub project_id: Option<Uuid>,
    pub version: u64,
    pub status: RequestStatus,
    pub boss_sessions: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub coordinator_session: Option<Uuid>,
    /// An admitted coordinator turn remains pending until the runtime settles it.
    #[serde(default)]
    pub coordinator_turns: std::collections::BTreeMap<Uuid, Option<bool>>,
    /// Prompts for which the coordinator admitted work to report directly.
    #[serde(default)]
    pub delegated_prompts: std::collections::BTreeSet<Uuid>,
    #[serde(default)]
    pub planning_sessions: Vec<Uuid>,
    /// Input was durably submitted, but no reliable settlement survived shutdown.
    #[serde(default)]
    pub unconfirmed_turns: std::collections::BTreeSet<Uuid>,
    /// Older employee attempts remain linked for history after a request reopens.
    #[serde(default)]
    pub current_employees_from: usize,
    pub employees: Vec<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatRequestStatus")]
pub enum RequestStatus {
    Received,
    Active,
    Blocked,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatEvent")]
pub struct Event {
    /// Stable ID supplied by the producer and reused on retry.
    pub id: Uuid,
    pub created_at: u64,
    pub request_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub outcome_id: Option<Uuid>,
    pub content: EventContent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename = "BossChatEventContent")]
pub enum EventContent {
    Answer { text: String },
    Blocker { text: String, urgent: bool },
    Decision { text: String },
    Outcome { text: String },
    Deliverable { deliverable_id: Uuid },
}

/// A transcript row. Repeated context shares the original event identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatAppearance")]
pub struct Appearance {
    pub id: Uuid,
    pub event_id: Uuid,
    pub group_id: Uuid,
    pub repeated_context: bool,
    pub priority_after: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub priority_before: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatReplyTarget")]
pub struct ReplyTarget {
    pub event_id: Uuid,
    pub appearance_id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatReadPosition")]
pub struct ChatReadPosition {
    pub first_unread: Option<Uuid>,
}

/// The first and last conversation appearances at least partly in view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatViewport")]
pub struct ChatViewport {
    pub first: Uuid,
    pub last: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_position: Option<ChatReadPosition>,
}
