//! Check both directions against the existing Rust protocol on loopback only.
use anyhow::{Context, Result};
use iroh::{Endpoint, EndpointAddr, endpoint::presets, protocol::Router};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{net::SocketAddr, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::oneshot,
};
use waku_share::friends::{self, FriendStore, FriendsProtocol, RequestDecision};

#[tokio::test]
async fn interoperates_with_rust_friends() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(25), exercise()).await?
}

async fn exercise() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let secret = waku_share::identity::load_or_create(dir.path())?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_goddard-iroh"))
        .arg(dir.path())
        .arg("--loopback")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().context("stdin")?;
    let mut output = BufReader::new(child.stdout.take().context("stdout")?).lines();
    let ready: Value = serde_json::from_str(&output.next_line().await?.context("ready")?)?;
    assert_eq!(ready["peer"], secret.public().to_string());
    let port = u16::try_from(ready["port"].as_u64().context("port")?)?;
    let addr =
        EndpointAddr::new(secret.public()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
    let ep = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .bind()
        .await?;
    let store = Arc::new(Mutex::new(FriendStore::default()));
    let protocol = FriendsProtocol::new(
        Arc::new(|_, name| {
            let (tx, rx) = oneshot::channel();
            let decision = if name == "Go" {
                RequestDecision::Accept {
                    our_name: "Rust".into(),
                }
            } else {
                RequestDecision::Decline
            };
            let _ = tx.send(decision);
            rx
        }),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        store.clone(),
    );
    let router = Router::builder(ep.clone())
        .accept(friends::ALPN_FRIENDS, protocol)
        .spawn();
    let cmd = json!({"op":"send","id":1,"peer":ep.id(),"port":ep.bound_sockets()[0].port(),"body":{"FriendRequest":{"name":"Go"}}});
    input.write_all(format!("{cmd}\n").as_bytes()).await?;
    let reply: Value = serde_json::from_str(&output.next_line().await?.context("reply")?)?;
    assert_eq!(reply["body"], json!({"FriendAccept":{"name":"Rust"}}));
    assert!(store.lock().is_friend(&secret.public()));
    let requester = friends::send_friend_request(&ep, addr, "Rust", &store);
    let responder = async {
        let msg: Value = serde_json::from_str(&output.next_line().await?.context("request")?)?;
        assert_eq!(msg["peer"], ep.id().to_string());
        assert_eq!(msg["body"], json!({"FriendRequest":{"name":"Rust"}}));
        let response = json!({"op":"reply","id":msg["id"],"body":{"FriendAccept":{"name":"Go"}}});
        input.write_all(format!("{response}\n").as_bytes()).await?;
        anyhow::Ok(())
    };
    let (name, ()) = tokio::try_join!(requester, responder)?;
    assert_eq!(name, "Go");
    drop(input);
    assert!(child.wait().await?.success());
    router.shutdown().await?;
    Ok(())
}
