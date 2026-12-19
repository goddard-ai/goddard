//! Rust client checks corresponding to waku-server's runtime lifecycle tests.
use anyhow::{Result, ensure};
use std::{
    io::{self, Write},
    time::Duration,
};
use uuid::Uuid;
use waku_client::{
    Command, DaemonClient, DaemonSupervisor, ResponsePayload, WireDriverStartOptions,
};

const TIMEOUT: Duration = Duration::from_secs(1);

pub fn run(address: &str, scenario: &str) -> Result<()> {
    let session = Uuid::new_v4();
    let runtime = Uuid::new_v4();
    let start = |client: &DaemonClient| -> Result<()> {
        let response = client.request(
            session,
            runtime,
            Command::Start {
                options: WireDriverStartOptions {
                    provider: "codex".into(),
                    binary: "codex".into(),
                    cwd: ".".into(),
                    mode: "fullAccess".into(),
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    read_own_transcript: false,
                    provider_cursor: None,
                },
            },
        )?;
        ensure!(
            matches!(
                response,
                ResponsePayload::Started {
                    supports_steer: true,
                    ..
                }
            ),
            "expected started"
        );
        Ok(())
    };
    let attach = |client: &DaemonClient, expected: Option<Uuid>| -> Result<()> {
        let response = client.request(session, Uuid::nil(), Command::AttachSession)?;
        ensure!(
            matches!(response,ResponsePayload::SessionRuntime{runtime_id,supports_steer:true,..} if runtime_id==expected),
            "incorrect attached runtime"
        );
        Ok(())
    };
    if scenario == "reconnect" {
        let supervisor = DaemonSupervisor::connect(address, "secret".into())?;
        let clients = supervisor.subscribe_clients();
        let initial = clients.recv_timeout(TIMEOUT)?;
        start(&initial)?;
        println!("ready");
        io::stdout().flush()?;
        let replacement = clients.recv_timeout(Duration::from_secs(5))?;
        ensure!(!initial.same_connection(&replacement));
        return attach(&replacement, Some(runtime));
    }
    let connect = || DaemonClient::connect(address, "secret".into());
    if scenario == "runtime" {
        ensure!(DaemonClient::connect(address, "wrong-secret".into()).is_err());
        let client = connect()?;
        ensure!(client.daemon_commit() == Some("abc1234"));
        ensure!(client.daemon_version() == "0.1.0");
        start(&client)?;
        let events = client.subscribe(session, runtime);
        let first = events.recv_timeout(TIMEOUT)?;
        ensure!(
            first.runtime_id == runtime && first.sequence == 1 && first.event.kind == "connected"
        );
        client.shutdown();
        ensure!(
            matches!(
                events.recv_timeout(TIMEOUT),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected)
            ),
            "subscriber still connected"
        );
        return Ok(());
    }
    let source = connect()?;
    let source_events = source.subscribe(session, runtime);
    start(&source)?;
    ensure!(source_events.recv_timeout(TIMEOUT)?.event.kind == "connected");
    let late = connect()?;
    attach(&late, Some(runtime))?;
    let late_events = late.subscribe(session, runtime);
    let replay = late_events.recv_timeout(TIMEOUT)?;
    ensure!(replay.sequence == 1 && replay.event.kind == "connected");
    let prompt = "streamed from the first client";
    source.request(
        session,
        runtime,
        Command::Prompt {
            runtime_mode: None,
            prompt: prompt.into(),
            turn_id: None,
            message_id: None,
            hidden: false,
            attachments: Vec::new(),
        },
    )?;
    for events in [&source_events, &late_events] {
        let live = events.recv_timeout(TIMEOUT)?;
        ensure!(
            live.sequence == 2 && live.event.kind == "textDelta" && live.event.payload == prompt
        );
    }
    if scenario == "late" {
        source.shutdown();
        return Ok(());
    }
    source.request(session, runtime, Command::CloseSession)?;
    let fresh = connect()?;
    attach(&fresh, None)?;
    let stale = fresh.subscribe(session, runtime);
    ensure!(
        stale.recv_timeout(Duration::from_millis(100)).is_err(),
        "closed runtime replayed to fresh client"
    );
    source.shutdown();
    Ok(())
}
