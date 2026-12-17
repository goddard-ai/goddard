use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, ensure};
use serde_json::{Value, json};
use tungstenite::{Message, client};
use uuid::Uuid;
use waku_protocol::{PROTOCOL_VERSION, Request, ResponsePayload};
use waku_server::{Backend, EventSink, ServerOptions, serve};

#[derive(Default)]
struct ScopedBackend {
    calls: AtomicUsize,
}

impl Backend for ScopedBackend {
    fn authenticate_agent(&self, token: &str) -> Option<Uuid> {
        (token == "agent-fixture-token").then(|| Uuid::from_u128(42))
    }

    fn handle(
        &self,
        _request: Request,
        _events: EventSink,
        _agent: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(ResponsePayload::Ack)
    }
}

#[test]
fn malformed_command_is_decoded_before_agent_scope() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(ScopedBackend::default());
    let server = {
        let shutdown = shutdown.clone();
        let backend = backend.clone();
        std::thread::spawn(move || {
            serve(
                listener,
                "primary-fixture-token".into(),
                backend,
                shutdown,
                ServerOptions::default(),
            )
        })
    };

    let result = (|| -> anyhow::Result<()> {
        let stream = TcpStream::connect(address)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (mut socket, _) = client(format!("ws://{address}/v1"), stream)?;
        socket.send(Message::Text(
            json!({"type":"hello", "protocolVersion":PROTOCOL_VERSION,
                "token":"agent-fixture-token", "clientId":Uuid::new_v4()})
            .to_string()
            .into(),
        ))?;
        let hello: Value = serde_json::from_str(&socket.read()?.into_text()?)?;
        ensure!(hello["type"] == "hello", "unexpected hello: {hello}");

        let id = Uuid::new_v4();
        socket.send(Message::Text(
            json!({"type":"request", "requestId":id, "sessionId":Uuid::nil(),
                "runtimeId":Uuid::nil(), "command":{"type":"transcribe"}})
            .to_string()
            .into(),
        ))?;
        let response: Value = serde_json::from_str(&socket.read()?.into_text()?)?;
        ensure!(
            response["requestId"] == id.to_string(),
            "wrong response: {response}"
        );
        let message = response["outcome"]["error"]["message"]
            .as_str()
            .context("missing error message")?;
        ensure!(
            message.contains("daemon could not decode request") && message.contains("pcm"),
            "unexpected malformed-command response: {response}"
        );
        ensure!(
            backend.calls.load(Ordering::Relaxed) == 0,
            "backend was called"
        );
        Ok(())
    })();
    shutdown.store(true, Ordering::Release);
    server.join().unwrap().unwrap();
    result.unwrap();
}
