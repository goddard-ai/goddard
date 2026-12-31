//! One capability-scoped connection per managed attempt. The existing
//! scenario socket's acknowledgement never enters this state machine.
use super::{Binding, Event, Guide, Placement, Readiness, ReadyReceipt};
use serde::Deserialize;
use serde_json::json;
use std::{
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
};
use uuid::Uuid;

pub(super) const READY_TIMEOUT: Duration = Duration::from_secs(60);
const LEASE_TTL: Duration = Duration::from_secs(3);
const RENEW: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Callback {
    Ready {
        binding: Binding,
        seeded: bool,
        visible: bool,
        overlay: bool,
    },
    Alive {
        receipt: Uuid,
    },
    Placement {
        lease: Uuid,
        placement: Placement,
    },
    ActionObserved {
        receipt: Uuid,
    },
}

#[derive(Default)]
struct Validity {
    receipt: Option<ReadyReceipt>,
    expires: Option<Instant>,
}

pub(super) struct Target {
    url: String,
    commands: Sender<bool>,
    events: Receiver<Event>,
    validity: Arc<Mutex<Validity>>,
}

impl Target {
    pub(super) fn start(
        binding: Binding,
        guide: Guide,
        origin: Option<String>,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let capability_path = format!("/guided/{}", Uuid::new_v4());
        let url = format!("ws://{}{capability_path}", listener.local_addr()?);
        let (commands, requests) = mpsc::channel();
        let (events, receive) = mpsc::channel();
        let validity = Arc::new(Mutex::new(Validity::default()));
        let shared = validity.clone();
        thread::Builder::new()
            .name("qa-prepared-target".into())
            .spawn(move || {
                let context = Context {
                    binding,
                    guide,
                    events,
                    validity: shared,
                };
                serve(
                    listener,
                    &capability_path,
                    &origin.into_iter().collect::<Vec<_>>(),
                    requests,
                    &context,
                );
                let mut validity = context
                    .validity
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                let event = if validity.receipt.is_some() {
                    Event::TargetLost
                } else {
                    Event::ReadinessUnavailable
                };
                *validity = Validity::default();
                let _ = context.events.send(event);
            })?;
        Ok(Self {
            url,
            commands,
            events: receive,
            validity,
        })
    }

    pub(super) fn url(&self) -> &str {
        &self.url
    }

    pub(super) fn next_event(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub(super) fn is_current(&self, receipt: &ReadyReceipt) -> bool {
        let validity = self
            .validity
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        validity.receipt.as_ref() == Some(receipt)
            && validity
                .expires
                .is_some_and(|expiry| expiry > Instant::now())
    }

    pub(super) fn show_guidance(&self, show: bool) {
        let _ = self.commands.send(show);
    }
}

struct Context {
    binding: Binding,
    guide: Guide,
    events: Sender<Event>,
    validity: Arc<Mutex<Validity>>,
}

fn serve(
    listener: TcpListener,
    path: &str,
    origins: &[String],
    requests: Receiver<bool>,
    context: &Context,
) {
    let deadline = Instant::now() + READY_TIMEOUT;
    let mut show = true;
    while Instant::now() < deadline {
        match requests.try_recv() {
            Ok(value) => show = value,
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        if let Ok((stream, _)) = listener.accept()
            && let Ok(socket) = accept_target(stream, origins, path)
            && socket.get_ref().set_nonblocking(true).is_ok()
        {
            // The capability is consumed at the first successful connection.
            // Even a matching reconnect must start a fresh attempt.
            drop(listener);
            let _ = session(socket, requests, context, deadline, show);
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn session(
    mut socket: WebSocket<TcpStream>,
    requests: Receiver<bool>,
    context: &Context,
    deadline: Instant,
    mut show: bool,
) -> anyhow::Result<()> {
    send(
        &mut socket,
        json!({"type": "run", "binding": context.binding}),
    )?;
    let mut receipt: Option<ReadyReceipt> = None;
    let mut action_observed = false;
    let mut overlay = false;
    let mut alive_until = deadline;
    let mut next_renew = Instant::now();
    let mut lease = Uuid::new_v4();
    let mut last_placement = None;
    while Instant::now() < alive_until {
        match requests.try_recv() {
            Ok(value) => {
                show = value;
                lease = Uuid::new_v4();
                next_renew = Instant::now();
                last_placement = None;
            }
            Err(TryRecvError::Disconnected) => {
                let _ = send(&mut socket, json!({"type": "revoke"}));
                return Ok(());
            }
            Err(TryRecvError::Empty) => {}
        }
        match socket.read() {
            Ok(Message::Text(text)) => match serde_json::from_str::<Callback>(&text) {
                Ok(Callback::Ready {
                    binding,
                    seeded: true,
                    visible: true,
                    overlay: supported,
                }) if receipt.is_none()
                    && binding == context.binding
                    && binding.scenario.is_some() =>
                {
                    let ready = ReadyReceipt {
                        id: Uuid::new_v4(),
                        binding,
                        mode: Readiness::Prepared,
                    };
                    send(
                        &mut socket,
                        json!({"type": "readyAccepted", "receipt": ready.id}),
                    )?;
                    alive_until = Instant::now() + LEASE_TTL;
                    *context
                        .validity
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner()) = Validity {
                        receipt: Some(ready.clone()),
                        expires: Some(alive_until),
                    };
                    overlay = supported;
                    receipt = Some(ready.clone());
                    let _ = context.events.send(Event::Ready(ready));
                }
                Ok(Callback::Alive { receipt: id })
                    if receipt.as_ref().is_some_and(|ready| ready.id == id) =>
                {
                    alive_until = Instant::now() + LEASE_TTL;
                    context
                        .validity
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .expires = Some(alive_until);
                }
                Ok(Callback::Placement {
                    lease: seen,
                    placement,
                }) if overlay
                    && receipt.is_some()
                    && show
                    && seen == lease
                    && last_placement != Some(placement) =>
                {
                    if placement == Placement::Hidden {
                        show = false;
                        next_renew = Instant::now();
                    } else {
                        last_placement = Some(placement);
                        let _ = context.events.send(Event::Placement(placement));
                    }
                }
                Ok(Callback::ActionObserved { receipt: id })
                    if !action_observed && receipt.as_ref().is_some_and(|ready| ready.id == id) =>
                {
                    action_observed = true;
                    let _ = context.events.send(Event::ActionObserved);
                }
                _ => {}
            },
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
        let now = Instant::now();
        if receipt.is_some() && now >= next_renew {
            if show && overlay {
                send(
                    &mut socket,
                    json!({
                        "type": "guide", "lease": lease, "ttlMs": LEASE_TTL.as_millis(),
                        "guide": context.guide
                    }),
                )?;
            } else {
                let placement = if show {
                    Placement::QaWindow
                } else {
                    Placement::Hidden
                };
                if last_placement != Some(placement) {
                    let _ = context.events.send(Event::Placement(placement));
                    last_placement = Some(placement);
                    send(&mut socket, json!({"type": "revoke"}))?;
                }
            }
            next_renew = now + RENEW;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = send(&mut socket, json!({"type": "revoke"}));
    Ok(())
}

fn send(socket: &mut WebSocket<TcpStream>, data: serde_json::Value) -> anyhow::Result<()> {
    socket.send(Message::text(data.to_string()))?;
    Ok(())
}

fn accept_target(
    stream: TcpStream,
    origins: &[String],
    capability_path: &str,
) -> anyhow::Result<WebSocket<TcpStream>> {
    let timeout = Some(Duration::from_millis(500));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let callback = |req: &Request, res: Response| {
        let mut headers = req.headers().get_all("origin").iter();
        let origin_allowed = headers
            .next()
            .is_none_or(|origin| origins.iter().any(|s| origin.as_bytes() == s.as_bytes()))
            && headers.next().is_none();
        let path_allowed = req.uri().path() == capability_path && req.uri().query().is_none();
        if origin_allowed && path_allowed {
            return Ok(res);
        }
        let mut rejected = ErrorResponse::new(None);
        *rejected.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
        Err(rejected)
    };
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(8192))
        .max_frame_size(Some(8192));
    tungstenite::accept_hdr_with_config(stream, callback, Some(config))
        .map_err(|_| anyhow::anyhow!("QA target handshake rejected"))
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn preparation_rejects_old_callbacks_and_consumes_one_target_and_guide_lease() {
        let binding = Binding {
            session: Uuid::new_v4(),
            attempt: Uuid::new_v4(),
            check: "pin".into(),
            check_version: 1,
            revision: "candidate".into(),
            target: Uuid::new_v4(),
            scenario: Some("atlas-pin".into()),
            scenario_version: 1,
            fixture: Uuid::new_v4(),
        };
        let guide = Guide {
            instruction: "Click Pin".into(),
            question: "Is Atlas first?".into(),
            anchor: None,
        };
        let target = Target::start(binding.clone(), guide, None).unwrap();
        let url = url::Url::parse(target.url()).unwrap();
        let connect = |path: &str| {
            let stream =
                TcpStream::connect((url.host_str().unwrap(), url.port().unwrap())).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            tungstenite::client(
                format!(
                    "ws://{}:{}{path}",
                    url.host_str().unwrap(),
                    url.port().unwrap()
                ),
                stream,
            )
        };
        assert!(connect("/old-capability").is_err());
        let (mut app, _) = connect(url.path()).unwrap();
        let receive = |app: &mut WebSocket<TcpStream>| {
            serde_json::from_str::<serde_json::Value>(app.read().unwrap().to_text().unwrap())
                .unwrap()
        };
        assert_eq!(receive(&mut app)["binding"], json!(binding));
        send(&mut app, json!({"type": "ack", "id": Uuid::new_v4()})).unwrap();
        let mut stale = binding.clone();
        stale.revision = "older".into();
        send(
            &mut app,
            json!({"type":"ready","binding":stale,"seeded":true,"visible":true,"overlay":true}),
        )
        .unwrap();
        assert!(
            target
                .events
                .recv_timeout(Duration::from_millis(120))
                .is_err()
        );
        send(
            &mut app,
            json!({"type":"ready","binding":binding,"seeded":true,"visible":true,"overlay":true}),
        )
        .unwrap();
        let accepted = receive(&mut app);
        let Event::Ready(receipt) = target.events.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("expected readiness");
        };
        assert_eq!(accepted["receipt"], json!(receipt.id));
        assert!(target.is_current(&receipt));
        let lease = receive(&mut app)["lease"].clone();
        target.show_guidance(false);
        assert_eq!(receive(&mut app)["type"], "revoke");
        assert!(matches!(
            target.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Placement(Placement::Hidden)
        ));
        target.show_guidance(true);
        let shown = receive(&mut app);
        assert_ne!(shown["lease"], lease);
        send(
            &mut app,
            json!({"type":"placement","lease":lease,"placement":"anchored"}),
        )
        .unwrap();
        assert!(
            target
                .events
                .recv_timeout(Duration::from_millis(120))
                .is_err()
        );
        app.close(None).unwrap();
        assert!(matches!(
            target.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::TargetLost
        ));
        assert!(!target.is_current(&receipt));
    }
}
