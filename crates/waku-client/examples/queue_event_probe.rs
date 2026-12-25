//! Test helper for the Go transport's Rust-client compatibility check.

use std::io::{self, Write};
use std::time::Duration;

use uuid::Uuid;
use waku_client::{
    Command, DaemonClient, ReplayCursor, ResponsePayload, event_from_wire,
    model::{DriverEvent, ProviderKind, QueuedMessageSource},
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
    if mode.as_deref() == Some("candidate") {
        let task = Uuid::parse_str(&args.next().ok_or_else(|| anyhow::anyhow!("missing task"))?)?;
        let client = DaemonClient::connect_with_resume(&address, "isolated-test".into(), vec![])?;
        let ResponsePayload::Settings { mut settings } =
            client.request(Uuid::nil(), Uuid::nil(), Command::GetSettings)?
        else {
            anyhow::bail!("expected daemon settings");
        };
        anyhow::ensure!(
            settings.agent_tools_enabled,
            "stored settings were not loaded"
        );
        anyhow::ensure!(
            settings.integrations_proxy_token.is_empty(),
            "proxy token was exposed"
        );
        settings.composer_drafts_experiment_enabled = !settings.composer_drafts_experiment_enabled;
        let expected = settings.composer_drafts_experiment_enabled;
        client.request(
            Uuid::nil(),
            Uuid::nil(),
            Command::UpdateSettings { settings },
        )?;
        let ResponsePayload::Settings { settings } =
            client.request(Uuid::nil(), Uuid::nil(), Command::GetSettings)?
        else {
            anyhow::bail!("expected updated daemon settings");
        };
        anyhow::ensure!(
            settings.composer_drafts_experiment_enabled == expected,
            "settings write did not persist"
        );
        let ResponsePayload::TaskState { sessions, .. } =
            client.request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)?
        else {
            anyhow::bail!("expected task catalog");
        };
        anyhow::ensure!(
            sessions.iter().any(|session| session.id == task),
            "task missing from catalog"
        );
        let ResponsePayload::Session {
            session: Some(session),
        } = client.request(
            task,
            Uuid::nil(),
            Command::HydrateSession { session_id: task },
        )?
        else {
            anyhow::bail!("expected hydrated session");
        };
        anyhow::ensure!(
            session.id == task && session.title == "Candidate task",
            "task hydration changed"
        );
        let binary = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing provider binary"))?;
        let ResponsePayload::ProviderProbe { probe, version } = client.request(
            Uuid::nil(),
            Uuid::nil(),
            Command::ProbeProvider {
                provider: ProviderKind::Codex,
                binary_override: Some(binary.clone()),
                discover_models: false,
                probe_version: true,
            },
        )?
        else {
            anyhow::bail!("expected provider probe");
        };
        anyhow::ensure!(
            probe.installed && probe.path.as_deref() == Some(std::path::Path::new(&binary)),
            "provider executable was not resolved"
        );
        anyhow::ensure!(
            version
                .as_deref()
                .is_some_and(|value| value.contains("1.2.3")),
            "provider version was not returned"
        );
        client.shutdown();
        return Ok(());
    }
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
