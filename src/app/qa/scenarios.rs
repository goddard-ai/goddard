//! One loopback listener per QA window. Clients can only acknowledge broadcasts.
use serde_json::json;
use std::{
    collections::HashMap,
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
};
use uuid::Uuid;

pub struct Server {
    pub url: String,
    send: Sender<Run>,
}
struct Run {
    name: String,
    reply: Sender<bool>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, tag = "type")]
enum ClientMessage {
    #[serde(rename = "ack")]
    Ack { id: Uuid },
}

impl Server {
    pub fn start(origins: Vec<String>) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("ws://{}", listener.local_addr()?);
        let (send, requests) = mpsc::channel();
        thread::Builder::new()
            .name("qa-scenarios".into())
            .spawn(move || serve(listener, requests, origins))?;
        Ok(Self { url, send })
    }
    pub fn run(&self, name: String) -> Receiver<bool> {
        let (reply, rx) = mpsc::channel();
        let _ = self.send.send(Run { name, reply });
        rx
    }
}
fn serve(listener: TcpListener, requests: Receiver<Run>, origins: Vec<String>) {
    let (connected, ready) = mpsc::sync_channel(16);
    let mut clients: Vec<WebSocket<TcpStream>> = vec![];
    let mut waiting = HashMap::<Uuid, (Instant, Sender<bool>)>::new();
    let mut handshakes = vec![];
    loop {
        handshakes.retain(|h: &thread::JoinHandle<()>| !h.is_finished());
        if clients.len() + handshakes.len() < 32
            && let Ok((stream, _)) = listener.accept()
        {
            let allowed = origins.clone();
            let tx = connected.clone();
            handshakes.push(thread::spawn(move || {
                let timeout = Some(Duration::from_secs(2));
                if stream.set_read_timeout(timeout).is_err()
                    || stream.set_write_timeout(timeout).is_err()
                {
                    return;
                }
                let callback = move |req: &Request, res: Response| {
                    if req
                        .headers()
                        .get_all("origin")
                        .iter()
                        .any(|v| !allowed.iter().any(|s| v.as_bytes() == s.as_bytes()))
                    {
                        let mut rejected = ErrorResponse::new(None);
                        *rejected.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                        return Err(rejected);
                    }
                    Ok(res)
                };
                let config = tungstenite::protocol::WebSocketConfig::default()
                    .max_message_size(Some(1024))
                    .max_frame_size(Some(1024));
                if let Ok(socket) =
                    tungstenite::accept_hdr_with_config(stream, callback, Some(config))
                    && socket.get_ref().set_nonblocking(true).is_ok()
                {
                    let _ = tx.try_send(socket);
                }
            }));
        }
        clients.extend(ready.try_iter());
        waiting.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(2));
        clients.retain_mut(|s| match s.read() {
            Ok(Message::Text(text)) => {
                if let Ok(ClientMessage::Ack { id }) = serde_json::from_str(&text)
                    && let Some((_, reply)) = waiting.remove(&id)
                {
                    let _ = reply.send(true);
                }
                true
            }
            Ok(Message::Close(_)) => false,
            Ok(_) => true,
            Err(tungstenite::Error::Io(e)) => e.kind() == std::io::ErrorKind::WouldBlock,
            Err(_) => false,
        });
        match requests.try_recv() {
            Ok(run) => {
                let id = Uuid::new_v4();
                let msg =
                    Message::text(json!({"type":"run","id":id,"scenario":run.name}).to_string());
                clients.retain_mut(|s| s.send(msg.clone()).is_ok());
                if clients.is_empty() {
                    let _ = run.reply.send(false);
                } else {
                    waiting.insert(id, (Instant::now(), run.reply));
                }
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_acknowledgements_resolve_a_broadcast() {
        let server = Server::start(vec![]).unwrap();
        assert!(
            !server
                .run("empty".into())
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
        );
        let connect = || {
            let stream = TcpStream::connect(server.url.trim_start_matches("ws://")).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            tungstenite::client(server.url.as_str(), stream).unwrap().0
        };
        let mut a = connect();
        let mut b = connect();
        let rx = server.run("failed-upload".into());
        let message = a.read().unwrap();
        assert_eq!(message, b.read().unwrap());
        let request: serde_json::Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        assert_eq!(request["scenario"], "failed-upload");
        let ack = |id| Message::text(json!({"type":"ack","id":id}).to_string());
        a.send(ack(json!(Uuid::new_v4()))).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        b.send(ack(request["id"].clone())).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
    }
}
