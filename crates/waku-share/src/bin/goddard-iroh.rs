//! Private stdio adapter for the Go daemon. Iroh authenticates the remote
//! identity. The parent owns all contact data, decisions and application state.
use std::{collections::HashMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, endpoint::presets};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::timeout,
};
use waku_share::friends::{ALPN_FRIENDS, FriendsMessage};

const STREAM_LIMIT: usize = 256 * 1024 * 1024;
const REQUEST_LIMIT: usize = 1024 * 1024;
const REPLY_LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(320);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    Watch {
        id: u64,
        peer: String,
        port: Option<u16>,
        body: Value,
    },
    Unwatch {
        id: u64,
    },
    Frame {
        id: u64,
        body: Option<Value>,
    },
    Provide {
        id: u64,
        transfer: String,
        path: PathBuf,
    },
    Fetch {
        id: u64,
        transfer: String,
        peer: String,
        ticket: String,
        target: PathBuf,
    },
    Release {
        transfer: String,
    },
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
    Feed {
        id: u64,
        peer: EndpointId,
        body: FriendsMessage,
        frames: mpsc::Sender<Option<Value>>,
    },
    FeedClosed(u64),
    WatchClosed(u64),
    Provided {
        id: u64,
        transfer: String,
        ticket: String,
        size: u64,
        tag: waku_share::TempTag,
    },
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
    write_frame(send, body, max).await?;
    send.finish()?;
    Ok(())
}

async fn write_frame(
    send: &mut iroh::endpoint::SendStream,
    body: &FriendsMessage,
    max: usize,
) -> Result<()> {
    let data = serde_json::to_vec(body)?;
    ensure!(data.len() <= max, "friends message too large");
    send.write_all(&u32::try_from(data.len())?.to_be_bytes())
        .await?;
    send.write_all(&data).await?;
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

#[derive(Debug)]
struct Handler {
    tx: mpsc::Sender<Event>,
    slots: tokio::sync::Semaphore,
}

impl ProtocolHandler for Handler {
    async fn accept(&self, conn: iroh::endpoint::Connection) -> Result<(), AcceptError> {
        let Ok(_slot) = self.slots.try_acquire() else {
            return Ok(());
        };
        incoming(conn, self.tx.clone())
            .await
            .map_err(|e| AcceptError::from(std::io::Error::other(e)))
    }
}

async fn incoming(conn: iroh::endpoint::Connection, events: mpsc::Sender<Event>) -> Result<()> {
    let (mut send, mut recv) = timeout(DEADLINE, conn.accept_bi()).await??;
    let body = timeout(DEADLINE, read(&mut recv, REQUEST_LIMIT)).await??;
    if matches!(body, FriendsMessage::SessionSubscribe { .. }) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (frames, rx) = mpsc::channel(256);
        events
            .send(Event::Feed {
                id,
                peer: conn.remote_id(),
                body,
                frames,
            })
            .await
            .map_err(|_| anyhow::anyhow!("parent closed"))?;
        let result = serve_feed(&conn, &mut send, rx).await;
        let _ = events.send(Event::FeedClosed(id)).await;
        return result;
    }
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
    if let Some(body) = timeout(DEADLINE, rx).await?? {
        write(&mut send, &body, limit).await?;
    } else {
        send.finish()?;
    }
    let _ = timeout(DEADLINE, conn.closed()).await;
    Ok(())
}

async fn serve_feed(
    conn: &iroh::endpoint::Connection,
    send: &mut iroh::endpoint::SendStream,
    mut rx: mpsc::Receiver<Option<Value>>,
) -> Result<()> {
    let mut first = true;
    loop {
        let frame = tokio::select! {
        _=conn.closed()=>return Ok(()),
        _=tokio::time::sleep(DEADLINE),if first=>break,
        frame=rx.recv()=>frame,
        };
        let Some(Some(value)) = frame else { break };
        let body: FriendsMessage = serde_json::from_value(value)?;
        let terminal = matches!(
            body,
            FriendsMessage::SharingRevoked | FriendsMessage::SessionDenied
        );
        ensure!(
            terminal
                || if first {
                    matches!(body, FriendsMessage::SessionSnapshot { .. })
                } else {
                    matches!(body, FriendsMessage::SessionEvent { .. })
                },
            "invalid feed frame"
        );
        timeout(DEADLINE, write_frame(send, &body, STREAM_LIMIT)).await??;
        first = false;
        if terminal {
            break;
        }
    }
    send.finish()?;
    let _ = timeout(DEADLINE, conn.closed()).await;
    Ok(())
}

async fn watch(
    endpoint: Endpoint,
    id: u64,
    peer: String,
    port: Option<u16>,
    body: Value,
    tx: &mpsc::Sender<Event>,
) -> Result<()> {
    let FriendsMessage::SessionSubscribe {
        origin_url,
        session_id,
        resume,
    } = serde_json::from_value(body)?
    else {
        anyhow::bail!("expected subscription")
    };
    let mut addr = EndpointAddr::new(peer.parse()?);
    if let Some(port) = port {
        addr = addr.with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)))
    }
    let (snapshot, conn, mut recv) = timeout(
        Duration::from_secs(60),
        waku_share::friends::subscribe_session(&endpoint, addr, &origin_url, session_id, resume),
    )
    .await??;
    ensure!(snapshot.id == session_id, "wrong session");
    tx.send(Event::Output(
        json!({"op":"snapshot","id":id,"body":snapshot}),
    ))
    .await
    .map_err(|_| anyhow::anyhow!("parent closed"))?;
    loop {
        let frame = waku_share::friends::read_session_frame(&mut recv).await?;
        let value = match frame {
            FriendsMessage::SessionEvent { event } if event.session_id == session_id => {
                json!({"op":"sessionEvent","id":id,"body":event})
            }
            FriendsMessage::SharingRevoked => json!({"op":"revoked","id":id}),
            _ => break,
        };
        let revoked = value["op"] == "revoked";
        if tx.send(Event::Output(value)).await.is_err() || revoked {
            break;
        }
    }
    conn.close(0u32.into(), b"done");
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
    let (tx, mut events) = mpsc::channel(32);
    let handler = Handler {
        tx: tx.clone(),
        slots: tokio::sync::Semaphore::new(128),
    };
    let node =
        Arc::new(waku_share::ShareNode::on_endpoint(&dir, ep.clone(), handler, None, ()).await?);
    let mut pins = HashMap::new();
    let mut transfers = HashMap::<String, tokio::task::AbortHandle>::new();
    let port = ep.bound_sockets().first().map(SocketAddr::port);
    emit(json!({"op":"ready","peer":ep.id(),"port":port})).await?;
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let mut pending = HashMap::new();
    let mut feeds = HashMap::new();
    let mut watches = HashMap::<u64, tokio::task::AbortHandle>::new();
    let mut next = 0u64;
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = tasks.join_next() => {},
            Some(event) = events.recv() => match event {
                Event::Output(value) => emit(value).await?,
                Event::Feed{id,peer,body,frames}=>{
                    feeds.insert(id,frames);
                    emit(json!({"op":"feed","id":id,"peer":peer,"body":body})).await?;
                }
                Event::FeedClosed(id)=>{feeds.remove(&id);emit(json!({"op":"feedClosed","id":id})).await?;}
                Event::WatchClosed(id)=>{watches.remove(&id);emit(json!({"op":"watchClosed","id":id})).await?;}
                Event::Provided{id,transfer,ticket,size,tag}=>{
                    if transfers.remove(&transfer).is_some(){
                        pins.insert(transfer,tag);
                        emit(json!({"op":"result","id":id,"ticket":ticket,"size":size})).await?;
                    }
                },
                Event::Request {peer,body,reply} => {
                    pending.retain(|_, tx: &mut oneshot::Sender<Option<FriendsMessage>>| !tx.is_closed());
                    next+=1;
                    pending.insert(next,reply);
                    emit(json!({"op":"request","id":next,"peer":peer,"body":body})).await?;
                }
            },
            line = input.next_line() => {
                let Some(line) = line? else {break};
                match serde_json::from_str(&line)? {
                    Command::Frame{id,body}=>{
                        if let Some(feed)=feeds.get(&id) && feed.try_send(body).is_err(){feeds.remove(&id);}
                    }
                    Command::Unwatch{id}=>if let Some(handle)=watches.remove(&id){handle.abort();},
                    Command::Watch{id,peer,port,body}=>{
                        if tasks.len()>=160 || local!=port.is_some(){
                            emit(json!({"op":"watchClosed","id":id})).await?;
                            continue;
                        }
                        let tx=tx.clone();
                        let endpoint=ep.clone();
                        let handle=tasks.spawn(async move{
                            if let Err(err)=watch(endpoint,id,peer,port,body,&tx).await && err.to_string()=="session sharing is off for that project" {
                                let _=tx.send(Event::Output(json!({"op":"denied","id":id}))).await;
                            }
                            let _=tx.send(Event::WatchClosed(id)).await;
                        });
                        watches.insert(id,handle);
                    }
                    Command::Reply{id,body} => if let Some(reply) = pending.remove(&id) {let _ = reply.send(body);},
                    Command::Parse{id,code} => match waku_share::identity::parse_friend_code(&code) {
                        Ok(peer) => emit(json!({"op":"result","id":id,"peer":peer})).await?,
                        Err(_) => emit(json!({"op":"result","id":id,"error":"invalid friend code"})).await?,
                    },
                    Command::Release{transfer}=>{
                        if let Some(job)=transfers.remove(&transfer){job.abort();}
                        pins.remove(&transfer);
                    }
                    Command::Provide{id,transfer,path}=>{
                        let node=node.clone();
                        let tx=tx.clone();
                        let key=transfer.clone();
                        let job=tasks.spawn(async move{
                            if !local{let _=timeout(Duration::from_secs(10),node.wait_online()).await;}
                            let event=match node.provide(&path).await{
                                Ok((ticket,tag,size))=>Event::Provided{id,transfer,ticket:ticket.to_string(),size,tag},
                                Err(_)=>Event::Output(json!({"op":"result","id":id,"error":"could not prepare file transfer"})),
                            };
                            let _=tx.send(event).await;
                        });
                        transfers.insert(key,job);
                    }
                    Command::Fetch{id,transfer,peer,ticket,target}=>{
                        let node=node.clone();
                        let tx=tx.clone();
                        let job=tasks.spawn(async move{
                            let result=async{
                                let ticket:waku_share::Ticket=ticket.parse()?;
                                ensure!(ticket.addr().id.to_string()==peer,"wrong ticket owner");
                                let mut last=None;
                                node.fetch(&ticket,|done|{
                                    let now=std::time::Instant::now();
                                    if last.is_none_or(|at|now.duration_since(at)>=Duration::from_millis(250)){
                                        last=Some(now);
                                        let _=tx.try_send(Event::Output(json!({"op":"progress","id":id,"done":done})));
                                    }
                                }).await?;
                                node.export(ticket.hash_and_format(),&target).await
                            }.await;
                            let result=if result.is_ok(){json!({"op":"result","id":id})}else{json!({"op":"result","id":id,"error":"friend download failed"})};
                            let _=tx.send(Event::Output(result)).await;
                        });
                        transfers.insert(transfer,job);
                    }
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
    while tasks.join_next().await.is_some() {}
    drop(pins);
    if let Ok(node) = Arc::try_unwrap(node) {
        node.shutdown().await?;
    }
    Ok(())
}
