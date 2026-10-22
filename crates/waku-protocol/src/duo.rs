//! Duo's projectless conversation and supervised delegation contract.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::model::{ProviderKind, RuntimeMode};

/// Derive installation-scoped identities from the durable Boss identity.
/// Different daemon catalogs can coexist in one desktop client.
pub fn session_id(boss_id: Uuid) -> Uuid {
    Uuid::from_u128(boss_id.as_u128() ^ 0x44554f00_24ef_0000_0000_8597b77c5601)
}

pub fn project_id(boss_id: Uuid) -> Uuid {
    Uuid::from_u128(boss_id.as_u128() ^ 0x44554f00_24ef_0000_0000_8597b77c5602)
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DuoOperation {
    /// Human-only: reopen the same conversation, preserving its model choice.
    Open {
        provider: ProviderKind,
        model: Option<String>,
        mode: RuntimeMode,
    },
    /// Duo-only: ask the existing Boss to supervise work. The project is
    /// context for this request, never a selection on the Duo conversation.
    Delegate {
        prompt: String,
        #[serde(default)]
        project_id: Option<Uuid>,
    },
    /// Boss-only: return a relevant result to Duo, which decides whether to
    /// tell the user. The request id correlates concurrent delegated work.
    Report { request_id: Uuid, text: String },
}

pub const INSTRUCTIONS: &str = "You are Duo, the user's ongoing, global assistant in Goddard. \
    This conversation is projectless and separate from Boss. Project mentions supply context \
    only for the message containing them; never retain a selected project and never ask the \
    user to select a project merely to chat. Write useful, moderately concise, speech-friendly \
    prose with short paragraphs. Your reply is the same text shown in chat and spoken aloud. \
    Avoid tables, Markdown decoration, raw URLs, and long code blocks. Put code, diffs, and logs \
    in accessible files and explain where to find them. To initiate work, use \
    goddard-agent boss script with op(#{type: \"duo\", action: #{type: \"delegate\", \
    prompt: \"the requested work\"}}), optionally including projectId in action. \
    Boss owns employee creation, supervision, and cancellation. Never create or supervise \
    employees yourself. Returned Boss reports are background context: decide whether a useful \
    update merits a reply to the user; do not blindly repeat every report. Stopping your \
    response or speech does not cancel work already delegated to Boss.";
