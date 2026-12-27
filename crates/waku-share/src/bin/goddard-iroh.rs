//! Private stdio adapter for the Go daemon. Iroh authenticates the remote
//! identity. The parent owns all contact data, decisions and application state.
use std::{collections::HashMap, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, endpoint::presets};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::timeout,
};
use waku_share::friends::{ALPN_FRIENDS, FriendsMessage};

const REQUEST_LIMIT: usize = 1024 * 1024;
const REPLY_LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(320);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    Send {
        id: u64,
        peer: String,
        port: Option<u16>,
        body: FriendsMessage,
    },
    Reply {
        id: u64,
        body: Option<FriendsMessage>,
    },
    Parse {
        id: u64,
        code: String,
    },
}

enum Event {
    Request {
        peer: EndpointId,
        body: FriendsMessage,
        reply: oneshot::Sender<Option<FriendsMessage>>,
    },
    Output(Value),
}

async fn write(
    send: &mut iroh::endpoint::SendStream,
    body: &FriendsMessage,
    max: usize,
) -> Result<()> {
    let data = serde_json::to_vec(body)?;
    ensure!(data.len() <= max, "friends message too large");
    send.write_all(&u32::try_from(data.len())?.to_be_bytes())
        .await?;
    send.write_all(&data).await?;
    send.finish()?;
    Ok(())
}

async fn read(recv: &mut iroh::endpoint::RecvStream, max: usize) -> Result<FriendsMessage> {
    let mut size = [0; 4];
    recv.read_exact(&mut size).await?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!(size <= max, "friends message too large");
    let mut buf = vec![0; size];
    recv.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

fn reply_limit(request: &FriendsMessage) -> usize {
    match request {
        FriendsMessage::SessionList { .. } => 4 * 1024 * 1024,
        _ => REPLY_LIMIT,
    }
}

async fn incoming(conn: iroh::endpoint::Connection, events: mpsc::Sender<Event>) -> Result<()> {
    let (mut send, mut recv) = conn.accept_bi().await?;
    let body = read(&mut recv, REQUEST_LIMIT).await?;
    let limit = reply_limit(&body);
    let (reply, rx) = oneshot::channel();
    events
        .send(Event::Request {
            peer: conn.remote_id(),
            body,
            reply,
        })
        .await
        .map_err(|_| anyhow::anyhow!("parent closed"))?;
    if let Some(body) = rx.await? {
        write(&mut send, &body, limit).await?;
    } else {
        send.finish()?;
    }
    conn.closed().await;
    Ok(())
}

async fn outgoing(
    endpoint: Endpoint,
    peer: &str,
    port: Option<u16>,
    body: FriendsMessage,
) -> Result<FriendsMessage> {
    let mut addr = EndpointAddr::new(peer.parse()?);
    if let Some(port) = port {
        addr = addr.with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    let conn = endpoint.connect(addr, ALPN_FRIENDS).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write(&mut send, &body, REQUEST_LIMIT).await?;
    let result = read(&mut recv, reply_limit(&body)).await;
    conn.close(0u32.into(), b"done");
    result
}

async fn emit(value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    let mut out = tokio::io::stdout();
    out.write_all(&bytes).await?;
    out.flush().await?;
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let dir = PathBuf::from(args.next().context("missing identity directory")?);
    let local = args.next().is_some_and(|arg| arg == "--loopback");
    // Never generate another identity if the parent's key disappears.
    let seed: [u8; 32] = std::fs::read(dir.join("friends-identity.key"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid identity"))?;
    let builder = if local {
        Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")?
    } else {
        Endpoint::builder(presets::N0)
            .user_data_for_address_lookup(waku_share::discover::WAKU_USER_DATA.parse()?)
    };
    let ep = builder
        .secret_key(SecretKey::from_bytes(&seed))
        .alpns(vec![ALPN_FRIENDS.to_vec()])
        .bind()
        .await?;
    if !local {
        ep.address_lookup()
            .context("missing address lookup")?
            .add(MdnsAddressLookup::builder().build(ep.id())?);
    }
    let port = ep.bound_sockets().first().map(SocketAddr::port);
    emit(json!({"op":"ready","peer":ep.id(),"port":port})).await?;
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let (tx, mut events) = mpsc::channel(32);
    let mut pending = HashMap::new();
    let mut next = 0u64;
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            Some(conn) = ep.accept(), if tasks.len()<128 => {
                let tx = tx.clone();
                tasks.spawn(async move {
                    let _ = timeout(DEADLINE, async {incoming(conn.await?,tx).await}).await;
                });
            }
            Some(_) = tasks.join_next() => pending.retain(|_, tx: &mut oneshot::Sender<Option<FriendsMessage>>| !tx.is_closed()),
            Some(event) = events.recv() => match event {
                Event::Output(value) => emit(value).await?,
                Event::Request {peer,body,reply} => {
                    next+=1;
                    pending.insert(next,reply);
                    emit(json!({"op":"request","id":next,"peer":peer,"body":body})).await?;
                }
            },
            line = input.next_line() => {
                let Some(line) = line? else {break};
                match serde_json::from_str(&line)? {
                    Command::Reply{id,body} => if let Some(reply) = pending.remove(&id) {let _ = reply.send(body);},
                    Command::Parse{id,code} => match waku_share::identity::parse_friend_code(&code) {
                        Ok(peer) => emit(json!({"op":"result","id":id,"peer":peer})).await?,
                        Err(_) => emit(json!({"op":"result","id":id,"error":"invalid friend code"})).await?,
                    },
                    Command::Send{id,peer,port,body} => {
                        if tasks.len()>=160 || local != port.is_some() {
                            emit(json!({"op":"result","id":id,"error":"peer transport unavailable"})).await?;
                            continue;
                        }
                        let tx=tx.clone();
                        let endpoint=ep.clone();
                        tasks.spawn(async move {
                            let value=match timeout(DEADLINE,outgoing(endpoint,&peer,port,body)).await {
                                Ok(Ok(reply))=>json!({"op":"result","id":id,"body":reply}),
                                _=>json!({"op":"result","id":id,"error":"friend connection failed"}),
                            };
                            let _=tx.send(Event::Output(value)).await;
                        });
                    }
                }
            }
        }
    }
    tasks.abort_all();
    ep.close().await;
    Ok(())
}
