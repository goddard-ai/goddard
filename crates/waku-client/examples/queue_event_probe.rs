//! Test helper for the Go transport's Rust-client compatibility check.

use std::io::{self, Write};
use std::time::Duration;

use uuid::Uuid;
use waku_client::{
    DaemonClient, event_from_wire,
    model::{DriverEvent, QueuedMessageSource},
};

fn main() -> anyhow::Result<()> {
    let address = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("missing address"))?;
    let id = Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;
    let client = DaemonClient::connect(&address, "secret".into())?;
    let events = client.subscribe(id, id);
    if !client.probe(Duration::from_secs(5)) {
        anyhow::bail!("subscription barrier failed");
    }
    println!("ready");
    io::stdout().flush()?;
    let event = events.recv_timeout(Duration::from_secs(5))?;
    let DriverEvent::QueuedMessagesChanged { messages } = event_from_wire(event.event)? else {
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
