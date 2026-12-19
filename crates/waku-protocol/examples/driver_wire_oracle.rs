//! Generate Rust client fixtures and validate Go event envelopes with the Rust decoder.
use std::io;
use uuid::Uuid;
use waku_protocol::model::{AgentSession, DriverEvent, ProviderKind};
use waku_protocol::{ServerMessage, WireDriverEvent, event_from_wire, event_to_wire};

// Keep these examples in sync with the wire assertions in protocol.rs.
fn client_fixtures() -> anyhow::Result<()> {
    use serde_json::json;
    use waku_protocol::model::{
        ActivityItem, ActivityKind, BOSS_SUMMON_TOOL_NAME, MEMORY_RECORD_TOOL_NAME,
    };
    use waku_protocol::persistence::{ComposerDraft, ComposerDraftChange, ComposerDraftTarget};
    use waku_protocol::{
        ClientMessage, Command, PROTOCOL_VERSION, ReplayCursor, SessionDetailTail,
    };

    let hello = ClientMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
        token: "fixture-token".into(),
        client_id: Uuid::from_u128(2),
        resume_from: vec![ReplayCursor {
            session_id: Uuid::nil(),
            runtime_id: Uuid::from_u128(1),
            epoch: Uuid::from_u128(3),
            sequence: 9,
        }],
    };
    let mut cards = Vec::new();
    for tool in [BOSS_SUMMON_TOOL_NAME, MEMORY_RECORD_TOOL_NAME, "read_file"] {
        let item = ActivityItem::new(None, ActivityKind::Tool, "tool", None, true)
            .with_tool_name(Some(tool));
        let event = event_to_wire(DriverEvent::RichActivity(item))?;
        cards.push(json!({"event":event, "detail":event.is_task_detail()}));
    }
    let save = Command::SaveTaskState {
        projects: Vec::new(),
        live_session_ids: Vec::new(),
        sessions: Vec::new(),
        session_tails: vec![SessionDetailTail {
            session_id: Uuid::from_u128(7),
            messages_from: 3,
            transcript_blocks_from: 2,
            prefix_signature: 42,
        }],
    };
    let draft = Command::ApplyComposerDraftChanges {
        changes: vec![ComposerDraftChange {
            target: ComposerDraftTarget::NewSession {
                project_id: Uuid::from_u128(7),
            },
            draft: Some(ComposerDraft {
                text: "unfinished".into(),
                attachments: Vec::new(),
                annotations: Vec::new(),
                inline_atoms: Vec::new(),
            }),
        }],
    };
    serde_json::to_writer(
        io::stdout().lock(),
        &json!({
            "hello":hello, "cards":cards, "save":save, "draft":draft
        }),
    )?;
    Ok(())
}

fn resource_fixtures() -> anyhow::Result<()> {
    use serde_json::{Value, json};
    use waku_protocol::resources::{Reservation, ResourceOperation, ResourceStatus};
    use waku_protocol::{Command, ResponsePayload};

    let (operations, rows): (Vec<Value>, Vec<Reservation>) =
        serde_json::from_reader(io::stdin().lock())?;
    // Invalid inputs are expected. Compare rejection separately from the
    // outer RPC error wording.
    let decoded: Vec<_> = operations
        .into_iter()
        .map(|value| serde_json::from_value::<ResourceOperation>(value).ok())
        .collect();
    let titles: Vec<_> = rows.iter().map(Reservation::waiting_title).collect();
    let command = Command::AgentResources {
        operation: ResourceOperation::Status { id: None },
    };
    let payload = ResponsePayload::AgentResources {
        status: ResourceStatus::default(),
    };
    serde_json::to_writer(
        io::stdout().lock(),
        &json!({
            "decoded": decoded, "titles": titles, "command": command, "payload": payload
        }),
    )?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let events: Vec<WireDriverEvent> = match std::env::args().nth(1).as_deref() {
        Some("exchanges") => {
            let pairs: Vec<(waku_protocol::ClientMessage, ServerMessage)> =
                serde_json::from_reader(io::stdin().lock())?;
            for (request, response) in &pairs {
                let (
                    waku_protocol::ClientMessage::Request(request),
                    ServerMessage::Response { request_id, .. },
                ) = (request, response)
                else {
                    anyhow::bail!("expected request and response");
                };
                anyhow::ensure!(request.request_id == *request_id, "mismatched request IDs");
            }
            serde_json::to_writer(io::stdout().lock(), &pairs)?;
            return Ok(());
        }
        Some("resources") => return resource_fixtures(),
        Some("client") => return client_fixtures(),
        Some("targeted") => {
            let mut session = AgentSession::new(Uuid::from_u128(9), ProviderKind::Codex);
            session.id = serde_json::from_reader(io::stdin().lock())?;
            vec![
                event_to_wire(DriverEvent::TaskViewSnapshot {
                    session: Box::new(session),
                    detail: true,
                    settle: false,
                })?,
                event_to_wire(DriverEvent::BossTerminalIntent {
                    title: "Build".into(),
                    cwd: "/workspace".into(),
                    command: None,
                })?,
            ]
        }
        Some("messages") => {
            let messages: Vec<ServerMessage> = serde_json::from_reader(io::stdin().lock())?;
            messages
                .into_iter()
                .map(|message| match message {
                    ServerMessage::Event(frame) => Ok(frame.event),
                    _ => anyhow::bail!("expected a sequenced event"),
                })
                .collect::<anyhow::Result<_>>()?
        }
        Some("events") => serde_json::from_reader(io::stdin().lock())?,
        _ => anyhow::bail!("expected client, resources, exchanges, events, messages or targeted"),
    };
    let restored = events
        .into_iter()
        .map(|event| event_to_wire(event_from_wire(event)?))
        .collect::<anyhow::Result<Vec<_>>>()?;
    serde_json::to_writer(io::stdout().lock(), &restored)?;
    Ok(())
}
