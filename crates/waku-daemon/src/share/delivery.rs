//! A file send completes locally once both the immutable blob and its
//! outbox record are durable. Network work never holds the command loop.
use super::*;
use std::fs;
use waku_share::{DiscoveryEvent, EndpointAddr, StreamExt, Ticket};

const RETENTION_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone)]
pub(super) struct Delivery {
    pub node: Arc<ShareNode>,
    pub state: Arc<Mutex<ShareInner>>,
    pub sink: Arc<Mutex<Option<FriendsSink>>>,
    pub dir: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    transfer: TransferInfo,
    ticket: String,
    expires: u64,
    // Older receivers cannot deduplicate. Never repeat an accepted offer.
    legacy: bool,
}

impl Entry {
    fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        let temp = path.with_extension("tmp");
        let mut file = fs::File::create(&temp)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        fs::rename(temp, path)?;
        Ok(())
    }
}

pub(super) struct Job {
    pub peer: EndpointId,
    pub wake: Arc<tokio::sync::Notify>,
    pub task: tokio::task::AbortHandle,
    pub path: PathBuf,
    pub ticket: String,
}

impl ShareInner {
    pub(super) fn finish(&mut self, id: Uuid, status: TransferStatus) -> anyhow::Result<()> {
        if let Some(job) = self.jobs.get(&id) {
            fs::remove_file(&job.path)?;
        }
        if let Some(job) = self.jobs.remove(&id) {
            job.task.abort();
            if let Some(tx) = &self.unpin {
                let _ = tx.send(id);
            }
        }
        if let Some(t) = self.transfers.iter_mut().find(|t| t.id == id) {
            t.status = status;
            if status == TransferStatus::Done {
                t.bytes_done = t.bytes_total;
            }
        }
        Ok(())
    }

    pub(super) fn receipt(&mut self, peer: EndpointId, receipt: &str) -> anyhow::Result<()> {
        let id = self.jobs.iter().find_map(|(&id, job)| {
            (job.peer == peer && (receipt == id.to_string() || receipt == job.ticket)).then_some(id)
        });
        if let Some(id) = id {
            self.finish(id, TransferStatus::Done)?;
        }
        Ok(())
    }
}

impl Delivery {
    pub async fn restore(&self) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir)?;
        // A crash can land between pinning and recording an offer, or
        // between deleting the record and releasing its persistent tag.
        let tags = self.node.store().tags();
        let mut pins = tags.list_prefix("friends/").await?;
        while let Some(pin) = pins.next().await {
            let name = pin?.name;
            if let Some(id) = std::str::from_utf8(&name.0)
                .ok()
                .and_then(|s| s.strip_prefix("friends/"))
                .and_then(|id| Uuid::parse_str(id).ok())
                && !self.path(id).try_exists()?
            {
                tags.delete(name.0).await?;
            }
        }
        for file in fs::read_dir(&self.dir)? {
            let path = file?.path();
            if path.extension().is_none_or(|s| s != "json") {
                continue;
            }
            let result = (|| {
                let entry: Entry = serde_json::from_slice(&fs::read(&path)?)?;
                anyhow::ensure!(path == self.path(entry.transfer.id), "wrong delivery id");
                self.schedule(entry)
            })();
            if let Err(error) = result {
                eprintln!("share: could not restore queued file: {error:#}");
            }
        }
        publish(&self.state, &self.sink);

        Ok(())
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    pub async fn enqueue(
        &self,
        peer: EndpointId,
        path: PathBuf,
        title: Option<String>,
        note: Option<String>,
    ) -> anyhow::Result<()> {
        let peer_name = self
            .state
            .lock()
            .store
            .lock()
            .friends
            .get(&peer)
            .context("unknown friend")?
            .name
            .clone();
        let (ticket, pin, size) = self.node.provide(&path).await?;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "files".into());
        let id = Uuid::new_v4();
        let entry = Entry {
            transfer: TransferInfo {
                id,
                direction: TransferDirection::Outgoing,
                peer_id: peer.to_string(),
                peer_name,
                title: title
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| file_name.clone()),
                file_name: Some(file_name),
                note,
                status: TransferStatus::Pending,
                bytes_done: 0,
                bytes_total: size,
                dest_dir: None,
                session_id: None,
            },
            ticket: ticket.to_string(),
            expires: now_ms() + RETENTION_MS,
            legacy: false,
        };
        let tags = self.node.store().tags();
        tags.set(format!("friends/{id}"), ticket.hash_and_format())
            .await?;
        drop(pin);
        if let Err(err) = entry
            .save(&self.path(id))
            .and_then(|_| self.schedule(entry))
        {
            let _ = tags.delete(format!("friends/{id}")).await;
            return Err(err);
        }
        publish(&self.state, &self.sink);
        Ok(())
    }

    fn schedule(&self, entry: Entry) -> anyhow::Result<()> {
        let peer: EndpointId = entry.transfer.peer_id.parse()?;
        let ticket: Ticket = entry.ticket.parse()?;
        let id = entry.transfer.id;
        let mut s = self.state.lock();
        let wake = Arc::new(tokio::sync::Notify::new());
        let this = self.clone();
        let signal = wake.clone();
        s.transfers.push(entry.transfer.clone());
        let original = entry.ticket.clone();
        let task = tokio::spawn(async move {
            this.run(peer, entry, ticket, signal).await;
        });
        s.jobs.insert(
            id,
            Job {
                peer,
                wake,
                task: task.abort_handle(),
                path: self.path(id),
                ticket: original,
            },
        );
        Ok(())
    }

    async fn run(
        &self,
        peer: EndpointId,
        mut entry: Entry,
        ticket: Ticket,
        wake: Arc<tokio::sync::Notify>,
    ) {
        let t = &entry.transfer;
        let id = t.id;
        let mut delay = 2;
        loop {
            let remaining = entry.expires.saturating_sub(now_ms());
            let status = if remaining == 0 {
                TransferStatus::Failed
            } else if !self.state.lock().store.lock().is_friend(&peer) {
                TransferStatus::Cancelled
            } else if entry.legacy {
                TransferStatus::Transferring
            } else {
                let current =
                    Ticket::new(self.node.addr(), ticket.hash(), ticket.format()).to_string();
                let (addr, name) = {
                    let mut s = self.state.lock();
                    let Some(job) = s.jobs.get_mut(&id) else {
                        return;
                    };
                    job.ticket = current.clone();
                    let name = s.store.lock().display_name.clone();
                    (s.address(peer), name)
                };
                let offer = friends::offer(
                    self.node.endpoint(),
                    addr,
                    Some(id),
                    &name,
                    t.file_name.as_deref().unwrap_or("files"),
                    Some(t.title.clone()),
                    t.bytes_total,
                    t.note.clone(),
                    &current,
                );
                let reply = tokio::time::timeout(
                    OFFER_TIMEOUT.min(Duration::from_millis(remaining)),
                    offer,
                )
                .await
                .context("offer timeout")
                .and_then(|r| r);
                use friends::OfferReply;
                match reply {
                    Ok(OfferReply::Declined) => TransferStatus::Failed,
                    Ok(OfferReply::Delivered) => TransferStatus::Done,
                    Ok(OfferReply::Legacy) => {
                        entry.legacy = true;
                        entry.ticket = current;
                        if self.state.lock().jobs.contains_key(&id)
                            && let Err(err) = entry.save(&self.path(id))
                        {
                            eprintln!("share: {id} saving legacy acceptance: {err}");
                        }
                        TransferStatus::Transferring
                    }
                    Ok(OfferReply::Accepted) => TransferStatus::Transferring,
                    Err(err) => {
                        eprintln!("share: {id} offer failed, retry in {delay}s: {err:#}");
                        TransferStatus::Pending
                    }
                }
            };
            let terminal = !matches!(
                status,
                TransferStatus::Pending | TransferStatus::Transferring
            );
            {
                let mut s = self.state.lock();
                if !s.jobs.contains_key(&id) {
                    return;
                }
                if terminal {
                    if let Err(err) = s.finish(id, status) {
                        eprintln!("share: {id} outbox cleanup failed: {err}");
                    }
                } else if let Some(row) = s.transfers.iter_mut().find(|row| row.id == id) {
                    row.status = status;
                }
            }
            publish(&self.state, &self.sink);
            if terminal && !self.state.lock().jobs.contains_key(&id) {
                return;
            }
            let seconds = if entry.legacy {
                900
            } else if status == TransferStatus::Transferring {
                30
            } else {
                delay
            };
            let wait = Duration::from_secs(seconds).min(Duration::from_millis(
                entry.expires.saturating_sub(now_ms()).max(1000),
            ));
            tokio::select! { _ = wake.notified()=>{}, _ = tokio::time::sleep(wait)=>{} }
            delay = (delay * 2).min(60);
        }
    }
}

#[derive(Default)]
pub(super) struct Presence {
    pub online: bool,
    pub nearby: bool,
    pub probing: bool,
    pub checked: u64,
    lan: Option<EndpointAddr>,
    last_direct: Option<std::net::SocketAddr>,
}

impl ShareInner {
    fn address(&self, peer: EndpointId) -> EndpointAddr {
        let Some(p) = self.presence.get(&peer) else {
            return EndpointAddr::new(peer);
        };
        let addr = p.lan.clone().unwrap_or_else(|| EndpointAddr::new(peer));
        if let Some(ip) = p.last_direct {
            return addr.with_ip_addr(ip);
        }
        addr
    }

    fn wake_peer(&self, peer: EndpointId) {
        for job in self.jobs.values().filter(|job| job.peer == peer) {
            job.wake.notify_one();
        }
    }
}

impl Delivery {
    pub fn probe(&self, peer: EndpointId, force: bool) {
        let addr = {
            let mut s = self.state.lock();
            if !s.store.lock().is_friend(&peer) {
                return;
            }
            let p = s.presence.entry(peer).or_default();
            let ttl = if p.online { PROBE_CACHE_MS } else { 2000 };
            if p.probing || (!force && now_ms().saturating_sub(p.checked) < ttl) {
                return;
            }
            p.probing = true;
            s.address(peer)
        };
        publish(&self.state, &self.sink);
        let this = self.clone();
        tokio::spawn(async move {
            let result = friends::probe(this.node.endpoint(), addr, PROBE_TIMEOUT).await;
            {
                let mut s = this.state.lock();
                let Some(p) = s.presence.get_mut(&peer) else {
                    return;
                };
                p.probing = false;
                let was_online = p.online;
                p.checked = now_ms();
                p.online = result.is_ok();
                p.nearby = false;
                match result {
                    Ok(direct) => {
                        p.last_direct = direct;
                        p.nearby = direct.is_some_and(|ip| {
                            p.lan
                                .as_ref()
                                .is_some_and(|addr| addr.ip_addrs().any(|hint| *hint == ip))
                        });
                        if !was_online {
                            s.wake_peer(peer);
                        }
                        let mut store = s.store.lock();
                        store.mark_seen(&peer);
                        let _ = store.save();
                    }
                    Err(err) => {
                        p.last_direct = None;
                        if was_online {
                            eprintln!(
                                "share: lost contact (LAN hint {}): {err:#}",
                                p.lan.is_some()
                            );
                        }
                    }
                }
            }
            publish(&this.state, &this.sink);
        });
    }

    pub async fn discover(&self) {
        let mut events = self.node.nearby().await;
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last = now_ms();
        let mut local = self.node.addr();
        loop {
            tokio::select! {
                Some(event) = events.next() => self.discovery_event(event),
                _ = tick.tick() => {
                    let now = now_ms();
                    let woke = now.saturating_sub(last) > 15_000;
                    last = now;
                    if woke {
                        self.node.endpoint().network_change().await;
                    }
                    let current = self.node.addr();
                    self.refresh(now, woke || local != current);
                    local = current;
                }
            }
        }
    }

    fn discovery_event(&self, event: DiscoveryEvent) {
        let peer = match event {
            DiscoveryEvent::Discovered { endpoint_info, .. } => {
                let peer = endpoint_info.endpoint_id;
                let addr = endpoint_info.to_endpoint_addr();
                let mut s = self.state.lock();
                if !s.store.lock().is_friend(&peer) {
                    return;
                }
                let p = s.presence.entry(peer).or_default();
                if p.lan.as_ref() == Some(&addr) {
                    return;
                }
                p.lan = Some(addr);
                s.wake_peer(peer);
                peer
            }
            DiscoveryEvent::Expired { endpoint_id } => {
                if self
                    .state
                    .lock()
                    .presence
                    .get_mut(&endpoint_id)
                    .and_then(|p| p.lan.take())
                    .is_none()
                {
                    return;
                }
                endpoint_id
            }
            _ => return,
        };
        self.probe(peer, true);
    }

    fn refresh(&self, now: u64, changed: bool) {
        let peers = {
            let s = self.state.lock();
            if changed {
                for job in s.jobs.values() {
                    job.wake.notify_one();
                }
            }
            let store = s.store.lock();
            store
                .friends
                .keys()
                .copied()
                .filter(|peer| {
                    changed
                        || s.presence
                            .get(peer)
                            .is_none_or(|p| now.saturating_sub(p.checked) >= PROBE_CACHE_MS)
                })
                .collect::<Vec<_>>()
        };
        for peer in peers {
            self.probe(peer, true);
        }
    }
}

// Scope sender-assigned IDs to the authenticated peer. An unrelated
// friend cannot claim another sender's completed directory.
fn local_id(peer: EndpointId, id: Uuid) -> Uuid {
    Uuid::new_v5(&id, peer.as_bytes())
}

pub(super) fn destination(dir: &std::path::Path, peer: EndpointId, id: Uuid) -> PathBuf {
    dir.join("transfers").join(local_id(peer, id).to_string())
}

pub(super) async fn receive(
    state: Arc<Mutex<ShareInner>>,
    sink: Arc<Mutex<Option<FriendsSink>>>,
    node: Arc<std::sync::OnceLock<std::sync::Weak<ShareNode>>>,
    dir: PathBuf,
    offer: OfferInfo,
) {
    let delivery_id = offer.delivery_id.unwrap_or_else(Uuid::new_v4);
    let dest_dir = destination(&dir, offer.from, delivery_id);
    let id = local_id(offer.from, delivery_id);
    {
        let mut s = state.lock();
        if dest_dir.is_dir() {
            return;
        }
        if let Some(row) = s.transfers.iter_mut().find(|t| t.id == id) {
            if row.status != TransferStatus::Failed {
                return;
            }
            row.status = TransferStatus::Transferring;
            row.bytes_done = 0;
        } else {
            s.transfers.push(TransferInfo {
                id,
                direction: TransferDirection::Incoming,
                peer_id: offer.from.to_string(),
                peer_name: offer.name.clone(),
                // Sender-chosen display title — the file
                // name on offers from older peers.
                title: offer
                    .title
                    .clone()
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| offer.file_name.clone()),
                file_name: Some(sanitize_link_component(&offer.file_name, "files")),
                note: offer.note.clone(),
                status: TransferStatus::Transferring,
                bytes_done: 0,
                bytes_total: offer.size,
                dest_dir: None,
                session_id: None,
            });
        }
    }
    publish(&state, &sink);
    let node = match node.get().and_then(std::sync::Weak::upgrade) {
        Some(node) => node,
        None => {
            // Runtime gone — fail the row instead of
            // panicking the task and stranding it.
            {
                let mut s = state.lock();
                if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
                    t.status = TransferStatus::Failed;
                }
            }
            publish(&state, &sink);
            return;
        }
    };
    let progress = {
        let state = state.clone();
        let sink = sink.clone();
        let mut last_publish = std::time::Instant::now();
        move |done: u64| {
            {
                let mut s = state.lock();
                if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
                    t.bytes_done = done;
                }
            }
            // Chunks can land faster than frames; cap the
            // broadcast at ~4 Hz. Completion publishes
            // unconditionally below.
            if last_publish.elapsed() >= Duration::from_millis(250) {
                last_publish = std::time::Instant::now();
                publish(&state, &sink);
            }
        }
    };
    let result = async {
        let ticket: waku_share::Ticket = offer.ticket.parse()?;
        anyhow::ensure!(ticket.addr().id == offer.from, "ticket sender mismatch");
        node.fetch(&ticket, progress).await?;
        // Only a fully exported directory is a delivery receipt.
        let staging = dir.join("transfers").join(format!(".partial-{id}"));
        // Never merge files from an interrupted export into a retry.
        if staging.try_exists()? {
            fs::remove_dir_all(&staging)?;
        }
        fs::create_dir_all(&staging)?;
        let dest = staging.join(sanitize_link_component(&offer.file_name, "files"));
        if let Err(error) = node.export(ticket.hash_and_format(), &dest).await {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
        {
            let s = state.lock();
            if s.transfers
                .iter()
                .any(|row| row.id == id && row.status == TransferStatus::Cancelled)
            {
                drop(s);
                fs::remove_dir_all(&staging)?;
                bail!("transfer cancelled");
            }
            fs::rename(&staging, &dest_dir)?;
        }
        let receipt = offer
            .delivery_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| offer.ticket.clone());
        // The done receipt is courtesy bookkeeping for
        // the sender — the bytes are already verified on
        // disk, so a missed callback must not fail the
        // transfer or hide the file.
        tokio::spawn(async move {
            let notified = tokio::time::timeout(
                NOTIFY_TIMEOUT,
                friends::notify_transfer_done(node.endpoint(), ticket.addr().clone(), &receipt),
            )
            .await;
            match notified {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    eprintln!("share: done-notify for transfer {id} failed: {error:#}")
                }
                Err(_) => eprintln!("share: done-notify for transfer {id} timed out"),
            }
        });
        anyhow::Ok(dest_dir)
    }
    .await;
    let (hook, notifier) = {
        let mut s = state.lock();
        if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
            match &result {
                Ok(dest) => {
                    t.status = TransferStatus::Done;
                    t.dest_dir = Some(dest.clone());
                    t.bytes_done = t.bytes_total;
                }
                Err(_) if t.status == TransferStatus::Cancelled => {}
                Err(error) => {
                    eprintln!("share: incoming transfer {id} failed: {error:#}");
                    t.status = TransferStatus::Failed;
                }
            }
        }
        let transfer = s.transfers.iter().find(|t| t.id == id).cloned();
        (
            transfer
                .filter(|t| t.status == TransferStatus::Done)
                .and_then(|t| {
                    let peer_name = resolved_peer_name(&s, &t.peer_id, &t.peer_name);
                    s.transfer_hook.clone().map(|h| (t, peer_name, h))
                }),
            s.task_notifier.clone(),
        )
    };
    if let Some((transfer, ..)) = &hook {
        link_transfer(&state, transfer);
    }
    if let Some((transfer, peer_name, hook)) = hook {
        let session_id = hook(&transfer, &peer_name);
        if let Some(session_id) = session_id {
            let mut s = state.lock();
            if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
                t.session_id = Some(session_id);
            }
        }
        if let Some(notifier) = notifier {
            notifier();
        }
    }
    publish(&state, &sink);
}

#[cfg(test)]
mod host_tests {
    use super::*;

    // Real QUIC and blob stores, explicit local addresses, no relay.
    // Drop every done callback to exercise recovery by replaying the offer.
    async fn fixture(dir: &std::path::Path, peer: EndpointId) -> Delivery {
        let service = ShareService::new(dir.to_owned(), "test".to_string());
        let store = service.state.lock().store.clone();
        store.lock().friends.insert(
            peer,
            Friend {
                name: "peer".into(),
                node_id: peer,
                added_at_ms: now_ms(),
                last_seen_ms: None,
                nickname: None,
            },
        );
        let node = Arc::new(std::sync::OnceLock::new());
        let proto = FriendsProtocol::new(
            Arc::new(|_, _| unreachable!()),
            {
                let state = service.state.clone();
                let sink = service.sink.clone();
                let dir = dir.to_owned();
                let node = node.clone();
                Arc::new(move |offer| {
                    tokio::spawn(receive(
                        state.clone(),
                        sink.clone(),
                        node.clone(),
                        dir.clone(),
                        offer,
                    ));
                })
            },
            Arc::new(|_, _| {}),
            store,
        )
        .with_delivery_check({
            let dir = dir.to_owned();
            move |peer, id| destination(&dir, peer, id).is_dir()
        });
        let secret = waku_share::identity::load_or_create(dir).unwrap();
        let share = Arc::new(
            ShareNode::spawn(dir, secret, RelayMode::Disabled, proto, None)
                .await
                .unwrap(),
        );
        node.set(Arc::downgrade(&share)).unwrap();
        Delivery {
            node: share,
            state: service.state.clone(),
            sink: service.sink.clone(),
            dir: dir.join("outbox"),
        }
    }

    async fn wait_until(condition: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(15), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("local transfer timed out");
    }

    #[tokio::test]
    async fn restart_and_lost_receipt_deliver_one_snapshot() {
        let root = std::env::temp_dir().join(format!("friends-{}", Uuid::new_v4()));
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let alice = waku_share::identity::load_or_create(&a).unwrap().public();
        let bob = waku_share::identity::load_or_create(&b).unwrap().public();
        let sender = fixture(&a, bob).await;
        sender.restore().await.unwrap();
        let file = a.join("message");
        fs::write(&file, b"original").unwrap();
        sender.enqueue(bob, file.clone(), None, None).await.unwrap();
        fs::write(&file, b"edited").unwrap();
        let id = sender.state.lock().transfers[0].id;
        {
            let mut state = sender.state.lock();
            state.receipt(alice, &id.to_string()).unwrap();
            state.jobs.remove(&id).unwrap().task.abort();
        }
        tokio::task::yield_now().await;
        Arc::into_inner(sender.node)
            .unwrap()
            .shutdown()
            .await
            .unwrap();

        let receiver = fixture(&b, alice).await;
        let sender = fixture(&a, bob).await;
        wait_until(|| {
            receiver.node.addr().ip_addrs().next().is_some()
                && sender.node.addr().ip_addrs().next().is_some()
        })
        .await;
        sender.state.lock().presence.entry(bob).or_default().lan = Some(receiver.node.addr());
        sender.probe(bob, true);
        wait_until(|| !sender.state.lock().presence[&bob].probing).await;
        assert!(sender.state.lock().snapshot().friends[0].nearby);
        sender.restore().await.unwrap();
        let dest = destination(&b, alice, id).join("message");
        wait_until(|| dest.exists()).await;
        assert_eq!(fs::read(dest).unwrap(), b"original");
        assert!(sender.path(id).exists());
        sender.state.lock().wake_peer(bob);
        wait_until(|| !sender.path(id).exists()).await;
        assert_eq!(
            sender.state.lock().transfers[0].status,
            TransferStatus::Done
        );
        assert_eq!(receiver.state.lock().transfers.len(), 1);

        // A second intentional send of identical bytes is a new delivery.
        fs::write(&file, b"original").unwrap();
        sender.enqueue(bob, file.clone(), None, None).await.unwrap();
        let second = sender.state.lock().transfers[1].id;
        wait_until(|| destination(&b, alice, second).is_dir()).await;
        assert_eq!(receiver.state.lock().transfers.len(), 2);
        sender
            .state
            .lock()
            .receipt(bob, &second.to_string())
            .unwrap();
        assert!(!sender.path(second).exists());

        sender.enqueue(bob, file, None, None).await.unwrap();
        let cancelled = sender.state.lock().transfers[2].id;
        sender
            .state
            .lock()
            .finish(cancelled, TransferStatus::Cancelled)
            .unwrap();
        assert!(!sender.path(cancelled).exists());
        tokio::task::yield_now().await;
        drop(sender);
        drop(receiver);
        fs::remove_dir_all(root).unwrap();
    }
}
