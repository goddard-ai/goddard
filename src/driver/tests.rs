use super::*;
use std::net::{Shutdown, TcpListener};
use std::sync::mpsc;
use std::thread;
use waku_client::{ClientMessage, Command, ResponseOutcome, ResponsePayload, ServerMessage};

#[test]
fn reconnect_sends_the_retained_agent_question() {
    reconnect_sends_retained_agent_request(false);
}

#[test]
fn reconnect_sends_the_retained_agent_rename() {
    reconnect_sends_retained_agent_request(true);
}

fn reconnect_sends_retained_agent_request(rename: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let task = uuid::Uuid::new_v4();
    let runtime = uuid::Uuid::new_v4();
    let epoch = uuid::Uuid::new_v4();
    let card = format!(
        "agent-{}-{}",
        if rename { "rename" } else { "ask" },
        uuid::Uuid::new_v4()
    );
    let expected = card.clone();
    let (disconnect_tx, disconnect_rx) = mpsc::channel();
    let (observed_tx, observed_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        for connection in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            socket
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            loop {
                if connection == 0 && disconnect_rx.try_recv().is_ok() {
                    let _ = socket.get_mut().shutdown(Shutdown::Both);
                    break;
                }
                let text = match socket.read() {
                    Ok(tungstenite::Message::Text(text)) => text,
                    Ok(tungstenite::Message::Close(_)) => break,
                    Ok(_) => continue,
                    Err(tungstenite::Error::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue;
                    }
                    Err(error) => panic!("fixture socket: {error}"),
                };
                let message: ClientMessage = serde_json::from_str(&text).unwrap();
                let (response, event) = match message {
                    ClientMessage::Hello { .. } => (
                        Some(ServerMessage::Hello {
                            protocol_version: waku_client::PROTOCOL_VERSION,
                            daemon_version: "fixture".into(),
                            daemon_commit: None,
                            agent_cli_available: false,
                            task_views_available: true,
                            transcript_windows_available: false,
                            landing_queue_available: false,
                            landing_receipts_available: false,
                        }),
                        None,
                    ),
                    ClientMessage::Request(request) => {
                        let mut event = None;
                        let payload = match request.command {
                            Command::GetSettings => ResponsePayload::Settings {
                                settings: Default::default(),
                            },
                            Command::AttachSession => ResponsePayload::SessionRuntime {
                                runtime_id: Some(runtime),
                                supports_steer: false,
                                supports_user_input_actions: false,
                            },
                            Command::SetTaskView {
                                pending_agent_ask,
                                pending_agent_rename,
                                ..
                            } => {
                                if connection == 0 {
                                    assert_eq!(pending_agent_ask, None);
                                    assert_eq!(pending_agent_rename, None);
                                    event = Some(if rename {
                                        (
                                            "permission",
                                            serde_json::json!({"requestId":expected,"title":"Rename?","detail":"Confirm","options":[]}),
                                            1,
                                        )
                                    } else {
                                        (
                                            "userInputRequested",
                                            serde_json::json!({"requestId":expected,"questions":[{"id":"q","header":"Decision","question":"Continue?","options":[],"multiSelect":false}]}),
                                            1,
                                        )
                                    });
                                } else {
                                    let pending = if rename {
                                        pending_agent_rename
                                    } else {
                                        pending_agent_ask
                                    };
                                    observed_tx.send(pending).unwrap();
                                    event = Some((
                                        "requestSettled",
                                        serde_json::json!({"requestId":expected}),
                                        2,
                                    ));
                                }
                                ResponsePayload::Ack
                            }
                            _ => ResponsePayload::Ack,
                        };
                        (
                            Some(ServerMessage::Response {
                                request_id: request.request_id,
                                outcome: ResponseOutcome::Ok { payload },
                            }),
                            event,
                        )
                    }
                    _ => (None, None),
                };
                if let Some(response) = response {
                    socket
                        .send(tungstenite::Message::Text(
                            serde_json::to_string(&response).unwrap().into(),
                        ))
                        .unwrap();
                }
                if let Some((kind, payload, sequence)) = event {
                    let message = ServerMessage::Event(waku_client::SequencedEvent {
                        session_id: task,
                        runtime_id: runtime,
                        epoch,
                        sequence,
                        event: waku_client::WireDriverEvent::new(kind, payload),
                    });
                    socket
                        .send(tungstenite::Message::Text(
                            serde_json::to_string(&message).unwrap().into(),
                        ))
                        .unwrap();
                    if connection == 1 {
                        return;
                    }
                }
            }
        }
    });
    let supervisor = waku_client::DaemonSupervisor::connect(&address, "fixture".into()).unwrap();
    let (wake, _wake_rx) = smol::channel::bounded(1);
    let (events, received) = event_channel(wake);
    let _driver = attach_remote(
        supervisor.clone(),
        supervisor.client(),
        task,
        runtime,
        false,
        false,
        None,
        events,
    )
    .unwrap();
    let first = received.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(match first.event {
        DriverEvent::UserInputRequested { request_id, .. } if !rename => request_id == card,
        DriverEvent::Permission { request_id, .. } if rename => request_id == card,
        _ => false,
    });
    disconnect_tx.send(()).unwrap();
    assert_eq!(
        observed_rx
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .as_deref(),
        Some(card.as_str())
    );
    let settled = received.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(settled.event, DriverEvent::RequestSettled { request_id } if request_id == card)
    );
    server.join().unwrap();
}
