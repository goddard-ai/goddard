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
    // A quoted event with its appearance, or a request ID alone for a direct panel send.
    pub reply_to: Option<Uuid>,
    pub reply_appearance: Option<Uuid>,
    /// Bounded display text for the selected reply source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_excerpt: Option<String>,
    pub routing: Routing,
}

impl Prompt {
    pub fn reply_target(&self) -> Option<ReplyTarget> {
        Some(ReplyTarget {
            event_id: self.reply_to?,
            appearance_id: self.reply_appearance?,
        })
    }
}

pub fn reply_preview(text: &str) -> String {
    let mut words = text.split_whitespace().peekable();
    let mut normalized = std::iter::from_fn(|| {
        let word = words.next()?;
        let separator = words.peek().map(|_| ' ');
        Some(word.chars().chain(separator))
    })
    .flatten();
    let mut preview: String = normalized.by_ref().take(140).collect();
    if normalized.next().is_some() {
        preview.push_str(" […]");
    }
    preview
}

/// Current generation of the Boss-owned timeline. Legacy transcript rows
/// have no entry. Intake quotes and coordinator briefings never cross here.
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatTimeline")]
pub struct Timeline {
    /// Desktop projection only. The wire cursor carries this flag.
    #[serde(skip)]
    #[ts(skip)]
    pub has_older: bool,
    /// Desktop-only provisional rows, excluded from read receipts and replies.
    #[serde(skip)]
    #[ts(skip)]
    pub live: std::collections::BTreeSet<Uuid>,
    /// Service-only delivery receipts reconstructed from earlier generations.
    #[serde(skip)]
    #[ts(skip)]
    pub cleared_card_ids: std::sync::Arc<std::collections::BTreeSet<Uuid>>,
    pub generation: u64,
    pub messages: std::collections::BTreeMap<Uuid, crate::model::Message>,
    pub notices: std::collections::BTreeMap<Uuid, RequestNotice>,
    pub events: std::collections::BTreeSet<Uuid>,
    pub cleared: Option<crate::model::Message>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatRequestNotice")]
pub enum RequestNotice {
    Started,
    Resumed,
    Updated,
}

/// Daemon-owned input committed with prompt acceptance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedSubmission {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<crate::PromptConfiguration>,
    pub id: Uuid,
    pub message: crate::model::Message,
    pub quote: Option<String>,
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
    /// Hidden coordinator turns keyed by employee report or handoff ID,
    /// pointing to the original prompt. Reset on reopen.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(skip)]
    pub recovery_prompts: std::collections::BTreeMap<Uuid, Uuid>,
    /// Private research continuations, including those superseded before delivery.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    #[ts(skip)]
    pub internal_reports: std::collections::BTreeSet<Uuid>,
    /// Private turns that resolve assignment handoffs. These are separate
    /// from failed delegations and never spend a request's retry budget.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    #[ts(skip)]
    pub handoff_turns: std::collections::BTreeSet<Uuid>,
    /// Follow-ups admitted after the request had completed or failed.
    #[serde(default)]
    pub resumed_prompts: std::collections::BTreeSet<Uuid>,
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

/// Service interpretation of the existing coordinator turn receipts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordinatorTurn {
    Pending,
    Unconfirmed,
    Settled(bool),
}

impl Request {
    pub fn following_up(&self) -> bool {
        self.status == RequestStatus::Active
            && self.handoff_turns.iter().any(|&id| {
                self.coordinator_turn(id) == Some(CoordinatorTurn::Pending)
            })
    }

    pub fn coordinator_turn(&self, prompt_id: Uuid) -> Option<CoordinatorTurn> {
        self.coordinator_turns
            .get(&prompt_id)
            .map(|result| self.decode_coordinator_turn(prompt_id, *result))
    }

    pub fn coordinator_turn_states(&self) -> impl Iterator<Item = CoordinatorTurn> + '_ {
        self.coordinator_turns
            .iter()
            .map(|(id, result)| self.decode_coordinator_turn(*id, *result))
    }

    fn decode_coordinator_turn(&self, prompt_id: Uuid, result: Option<bool>) -> CoordinatorTurn {
        match result {
            Some(success) => CoordinatorTurn::Settled(success),
            None if self.unconfirmed_turns.contains(&prompt_id) => CoordinatorTurn::Unconfirmed,
            None => CoordinatorTurn::Pending,
        }
    }

    /// Write the receipt in its existing wire and storage format.
    pub fn set_coordinator_turn(&mut self, prompt_id: Uuid, turn: CoordinatorTurn) {
        let result = match turn {
            CoordinatorTurn::Pending | CoordinatorTurn::Unconfirmed => None,
            CoordinatorTurn::Settled(success) => Some(success),
        };
        self.coordinator_turns.insert(prompt_id, result);
        if turn == CoordinatorTurn::Unconfirmed {
            self.unconfirmed_turns.insert(prompt_id);
        } else {
            self.unconfirmed_turns.remove(&prompt_id);
        }
    }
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

impl Event {
    /// Only an accepted employee success can trigger a completion alert.
    /// Status replies and failure notices also use the Outcome presentation.
    pub fn is_assignment_result(&self) -> bool {
        matches!(self.content, EventContent::Outcome { completion: Some(_), .. })
    }

    /// A proposal produced in response to an explicit, non-approval reply.
    pub fn revised_proposal_target(&self, prompt: &Prompt) -> Option<Uuid> {
        if self.parent_id == Some(prompt.id)
            && prompt.text != APPROVE_PROPOSAL
            && self.content.is_proposal()
        {
            prompt.reply_to
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatAnswerIntent")]
pub enum AnswerIntent {
    Proposal,
    Plan,
    Findings,
    Review,
    Summary,
}

/// The scope at publication stays fixed even when the parent later closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatCompletionScope")]
pub enum CompletionScope {
    Assignment,
    Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename = "BossChatEventContent")]
pub enum EventContent {
    Answer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        intent: Option<AnswerIntent>,
    },
    Planning {
        text: String,
        coordinator_turn_id: Uuid,
    },
    Blocker { text: String, urgent: bool },
    Decision { text: String },
    Outcome {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        completion: Option<CompletionScope>,
    },
    Deliverable { deliverable_id: Uuid },
}

/// The user result and the private report are independent deliveries.
pub fn assignment_completion_event_id(report: Uuid) -> Uuid {
    Uuid::from_u128(report.as_u128() ^ 0x41535349_474e_0000_0000_434f4d504c45)
}

/// Explicit user action submitted as a reply to the proposal's appearance.
pub const APPROVE_PROPOSAL: &str = "I approve this proposal. Proceed with the work described in the quoted proposal.";

pub fn has_proposal_heading(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        let heading = line.trim_start_matches('#');
        heading.len() < line.len()
            && heading.starts_with(' ')
            && heading.trim().eq_ignore_ascii_case("Proposal")
    })
}

impl EventContent {
    pub fn is_proposal(&self) -> bool {
        match self {
            Self::Answer { text, intent } => {
                *intent == Some(AnswerIntent::Proposal) || has_proposal_heading(text)
            }
            Self::Outcome { text, .. } => has_proposal_heading(text),
            _ => false,
        }
    }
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
    #[serde(default)]
    pub at_tail: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_position: Option<ChatReadPosition>,
}

#[cfg(test)]
mod logic_tests {
    use super::*;

    #[test]
    fn legacy_coordinator_receipts_round_trip_through_typed_states() {
        let pending = Uuid::from_u128(1);
        let unconfirmed = Uuid::from_u128(2);
        let settled = Uuid::from_u128(3);
        let legacy = serde_json::json!({
            "id": pending,
            "projectId": null,
            "version": 1,
            "status": "active",
            "bossSessions": [],
            "coordinatorTurns": {
                pending.to_string(): null,
                unconfirmed.to_string(): null,
                settled.to_string(): false,
            },
            "delegatedPrompts": [pending],
            "unconfirmedTurns": [unconfirmed],
            "planningSessions": [],
            "currentEmployeesFrom": 0,
            "employees": [],
        });
        let mut request: Request = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(
            request.coordinator_turn(pending),
            Some(CoordinatorTurn::Pending)
        );
        assert_eq!(
            request.coordinator_turn(unconfirmed),
            Some(CoordinatorTurn::Unconfirmed)
        );
        assert_eq!(
            request.coordinator_turn(settled),
            Some(CoordinatorTurn::Settled(false))
        );
        assert_eq!(serde_json::to_value(&request).unwrap(), legacy);

        request.set_coordinator_turn(unconfirmed, CoordinatorTurn::Settled(true));
        let saved = serde_json::to_value(request).unwrap();
        assert_eq!(saved["coordinatorTurns"][unconfirmed.to_string()], true);
        assert_eq!(saved["unconfirmedTurns"], serde_json::json!([]));
        assert_eq!(saved["delegatedPrompts"], legacy["delegatedPrompts"]);
    }
}

/// A reader owns the suffix starting at first. The epoch invalidates
/// cursors when a daemon reload loses its in-memory change index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "BossChatCursor")]
pub struct ChatCursor {
    pub epoch: Uuid,
    pub generation: u64,
    pub revision: u64,
    pub first: Option<Uuid>,
    pub has_more: bool,
}
