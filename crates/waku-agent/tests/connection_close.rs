//! The CLI must finish its WebSocket close before its process exits.
use std::{
    io::Read as _,
    net::TcpListener,
    process::Command,
    time::{Duration, Instant},
};

use tungstenite::Message;
use waku_protocol::{
    ClientMessage, Command as WireCommand, PROTOCOL_VERSION, ResponseOutcome, ResponsePayload,
    RpcError, ServerMessage,
};

#[test]
fn computer_js_bounds_a_request_even_when_the_daemon_never_answers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        assert!(matches!(
            serde_json::from_str::<ClientMessage>(socket.read().unwrap().to_text().unwrap())
                .unwrap(),
            ClientMessage::Hello { .. }
        ));
        socket
            .send(Message::Text(
                serde_json::to_string(&ServerMessage::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    daemon_version: "test".into(),
                    daemon_commit: None,
                    agent_cli_available: true,
                    task_views_available: false,
                    transcript_windows_available: false,
                    landing_queue_available: false,
                    landing_receipts_available: false,
                    checked_rewind_available: false,
                    checked_response_fork_available: false,
                    response_fork_receipts_available: false,
                    checked_auto_title_available: false,
                })
                .unwrap()
                .into(),
            ))
            .unwrap();
        let request = socket.read().unwrap();
        let ClientMessage::Request(request) =
            serde_json::from_str(request.to_text().unwrap()).unwrap()
        else {
            panic!("expected request");
        };
        assert!(matches!(
            request.command,
            WireCommand::AgentComputerUse {
                timeout_ms: Some(20),
                ..
            }
        ));
        // Keep transport healthy but deliberately never answer the RPC.
        loop {
            match socket.read() {
                Ok(Message::Close(_)) => {
                    let _ = socket.flush();
                    break;
                }
                Ok(Message::Ping(_)) => socket.flush().unwrap(),
                other => panic!("CLI failed to close after its request deadline: {other:?}"),
            }
        }
    });
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_goddard-agent"))
        .args(["computer", "js", "--text", "1", "--timeout-ms", "20"])
        .env(waku_protocol::DAEMON_ADDRESS_ENV, address)
        .env(waku_protocol::AGENT_TOKEN_ENV, "test-task-token")
        .env_remove(waku_protocol::RUNTIME_INGRESS_ENV)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("timed out waiting for Goddard daemon")
    );
    assert!(started.elapsed() < Duration::from_secs(4));
    server.join().unwrap();
}

#[test]
fn cli_closes_cleanly_after_success_and_failure_without_waiting_for_a_stalled_peer() {
    for (success, reply_to_close) in [(true, true), (false, true), (true, false)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let hello = socket.read().unwrap();
            let hello: ClientMessage = serde_json::from_str(hello.to_text().unwrap()).unwrap();
            assert!(matches!(hello, ClientMessage::Hello { .. }));
            socket
                .send(Message::Text(
                    serde_json::to_string(&ServerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: true,
                        task_views_available: false,
                        transcript_windows_available: false,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                        checked_rewind_available: false,
                        checked_response_fork_available: false,
                        response_fork_receipts_available: false,
                        checked_auto_title_available: false,
                    })
                    .unwrap()
                    .into(),
                ))
                .unwrap();
            let request = socket.read().unwrap();
            let request: ClientMessage = serde_json::from_str(request.to_text().unwrap()).unwrap();
            let ClientMessage::Request(request) = request else {
                panic!("expected request");
            };
            assert!(matches!(request.command, WireCommand::AgentListModels));
            let outcome = if success {
                ResponseOutcome::Ok {
                    payload: ResponsePayload::AgentModelOptions { options: vec![] },
                }
            } else {
                ResponseOutcome::Error {
                    error: RpcError {
                        message: "diagnostic RPC failure".into(),
                        i18n: None,
                        code: None,
                    },
                }
            };
            socket
                .send(Message::Text(
                    serde_json::to_string(&ServerMessage::Response {
                        request_id: request.request_id,
                        outcome,
                    })
                    .unwrap()
                    .into(),
                ))
                .unwrap();
            let closing = socket.read();
            assert!(
                matches!(closing, Ok(Message::Close(_))),
                "CLI exited without a WebSocket Close frame: {closing:?}"
            );
            if reply_to_close {
                // Server-side completion can return ConnectionClosed
                // after successfully writing the automatic Close reply.
                let flushed = socket.flush();
                assert!(
                    matches!(flushed, Ok(()) | Err(tungstenite::Error::ConnectionClosed)),
                    "could not complete closing handshake: {flushed:?}"
                );
            } else {
                // Do not let tungstenite flush its automatic Close reply:
                // the CLI must abandon an unresponsive peer within budget.
                let started = Instant::now();
                // A peer that exits mid-handshake reports EOF on Unix but a
                // reset (WSAECONNRESET) on Windows — either proves it is gone.
                match socket.get_mut().read(&mut [0]) {
                    Ok(0) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                        ) => {}
                    other => panic!("CLI stayed connected past the close budget: {other:?}"),
                }
                assert!(started.elapsed() < Duration::from_secs(2));
            }
        });
        let output = Command::new(env!("CARGO_BIN_EXE_goddard-agent"))
            .arg("models")
            .env(waku_protocol::DAEMON_ADDRESS_ENV, address)
            .env(waku_protocol::AGENT_TOKEN_ENV, "test-task-token")
            .env_remove(waku_protocol::RUNTIME_INGRESS_ENV)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "unexpected CLI status: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if success {
            assert_eq!(output.stdout, b"options: \n");
        } else {
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .starts_with("goddard-agent: diagnostic RPC failure")
            );
        }
        server.join().unwrap();
    }
}
