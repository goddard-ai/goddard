//! Test helper for the Go transport's Rust-client compatibility check.

use std::io::{self, Write};
use std::time::Duration;

use uuid::Uuid;
use waku_client::{
    DaemonClient, ReplayCursor, event_from_wire,
    model::{DriverEvent, QueuedMessageSource},
};

#[path = "queue_event_probe/runtime.rs"]
mod runtime;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let address = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing address"))?;
    let id = Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;
    let mode = args.next();
    if let Some(scenario @ ("runtime" | "late" | "late-close" | "reconnect")) = mode.as_deref() {
        return runtime::run(&address, scenario);
    }
    let (resume_from, expected_sequence) = if mode.as_deref() == Some("terminal") {
        (Vec::new(), 3)
    } else if let Some(epoch) = mode.as_deref() {
        (
            vec![ReplayCursor {
                session_id: id,
                runtime_id: id,
                epoch: Uuid::parse_str(epoch)?,
                sequence: 1,
            }],
            2,
        )
    } else {
        (Vec::new(), 1)
    };
    let client = DaemonClient::connect_with_resume(&address, "secret".into(), resume_from)?;
    let events = client.subscribe(id, id);
    if !client.probe(Duration::from_secs(5)) {
        anyhow::bail!("subscription barrier failed");
    }
    println!("ready");
    io::stdout().flush()?;
    let event = events.recv_timeout(Duration::from_secs(5))?;
    if event.sequence != expected_sequence {
        anyhow::bail!("unexpected replay sequence {}", event.sequence);
    }
    let decoded = event_from_wire(event.event)?;
    if mode.as_deref() == Some("terminal") {
        let DriverEvent::BossTerminalIntent {
            title,
            cwd,
            command,
        } = decoded
        else {
            anyhow::bail!("unexpected terminal event");
        };
        if title != "terminal" || cwd != "/tmp" || command.as_deref() != Some("printf test") {
            anyhow::bail!("terminal intent changed");
        }
        client.shutdown();
        return Ok(());
    }
    let DriverEvent::QueuedMessagesChanged { messages } = decoded else {
        anyhow::bail!("unexpected driver event");
    };
    if messages.len() != 1
        || messages[0].content != "parked agent prompt"
        || messages[0].id != Uuid::parse_str("00000000-0000-4000-8000-000000000002")?
        || messages[0].created_at != 1
        || !matches!(messages[0].source, QueuedMessageSource::Agent { sent_by: Some(sender) }
            if sender == Uuid::parse_str("00000000-0000-4000-8000-000000000003")?)
    {
        anyhow::bail!("queued message changed");
    }
    client.shutdown();
    Ok(())
}
