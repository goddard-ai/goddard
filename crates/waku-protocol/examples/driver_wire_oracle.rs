//! Validate Go event envelopes with the same decoder used by Rust clients.
use std::io;
use uuid::Uuid;
use waku_protocol::model::{AgentSession, DriverEvent, ProviderKind};
use waku_protocol::{ServerMessage, WireDriverEvent, event_from_wire, event_to_wire};

fn main() -> anyhow::Result<()> {
    let events: Vec<WireDriverEvent> = match std::env::args().nth(1).as_deref() {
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
        _ => anyhow::bail!("expected events, messages or targeted"),
    };
    let restored = events
        .into_iter()
        .map(|event| event_to_wire(event_from_wire(event)?))
        .collect::<anyhow::Result<Vec<_>>>()?;
    serde_json::to_writer(io::stdout().lock(), &restored)?;
    Ok(())
}
