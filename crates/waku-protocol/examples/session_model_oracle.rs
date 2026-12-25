//! Round-trip synthetic session fields through the desktop's AgentSession type.
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io;
use uuid::Uuid;
use waku_protocol::model::{ActivityItem, ActivityKind, AgentSession, ProviderKind, ReportTrigger};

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

// Compare activity metadata before the surrounding provider event is persisted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityCase {
    tool: String,
    title: String,
    id: Option<String>,
    complete: bool,
    arguments: Option<Value>,
    source: Option<Value>,
    output: Option<String>,
}

fn activity(input: ActivityCase) -> ActivityItem {
    let mut item = ActivityItem::new(
        input.id,
        ActivityKind::from_tool_name(&input.tool),
        input.title,
        None,
        input.complete,
    )
    .with_tool_name(Some(&input.tool));
    item.arguments = input.arguments.map(|args| args.to_string());
    item.output = input.output;
    item.refresh_activity_metadata();
    item.with_activity_source(input.source.as_ref())
}

fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("agent-transcript") {
        #[derive(Deserialize)]
        struct Input {
            session: AgentSession,
            turn: Option<usize>,
        }
        let input: Input = serde_json::from_reader(io::stdin().lock())?;
        serde_json::to_writer(io::stdout().lock(), &input.session.agent_transcript(input.turn))?;
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("activity") {
        let inputs: Vec<ActivityCase> = serde_json::from_reader(io::stdin().lock())?;
        let items: Vec<_> = inputs.into_iter().map(activity).collect();
        serde_json::to_writer(io::stdout().lock(), &items)?;
        return Ok(());
    }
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
