//! Round-trip synthetic session fields through the desktop's AgentSession type.
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io;
use uuid::Uuid;
use waku_protocol::model::{AgentSession, ProviderKind, ReportTrigger};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    fields: Map<String, Value>,
    prompt: Option<String>,
    submission: Option<Submission>,
    #[serde(default)]
    provider_titles: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    message: String,
    turn_id: Uuid,
    message_id: Uuid,
    sent_by_task: Option<Uuid>,
    #[serde(default)]
    hidden: bool,
    report_trigger: Option<ReportTrigger>,
}

fn main() -> anyhow::Result<()> {
    let input: Case = serde_json::from_reader(io::stdin().lock())?;
    let mut value =
        serde_json::to_value(AgentSession::new(Uuid::from_u128(9), ProviderKind::Codex))?;
    value.as_object_mut().unwrap().extend(input.fields);
    let mut session: AgentSession = serde_json::from_value(value)?;
    if let Some(prompt) = input.prompt {
        session.set_title_from_prompt(&prompt);
    }
    let adopted = input.submission.map(|submission| {
        session.adopt_submitted_prompt(
            &submission.message,
            submission.turn_id,
            submission.message_id,
            submission.sent_by_task,
            submission.hidden,
            submission.report_trigger,
        )
    });
    for title in input.provider_titles {
        session.set_provider_title(title);
        session = serde_json::from_value(serde_json::to_value(session)?)?;
    }
    let result = json!({
        "session": session,
        "adopted": adopted,
        "nativeId": session.provider_native_id(),
        "displayTitle": session.display_title(),
        "agentOwned": session.queued_messages.iter().map(|entry| entry.is_agent_owned()).collect::<Vec<_>>(),
    });
    println!("{result}");
    Ok(())
}
