use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::Mutex;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{HandshakeError, Message, WebSocket};
use uuid::Uuid;

use waku_protocol::MAX_WIRE_MESSAGE_BYTES;
use waku_protocol::{
    ClientMessage, Command, DaemonSettings, PROTOCOL_VERSION, ReplayCursor, Request,
    ResponseOutcome, ResponsePayload, RpcError, SequencedEvent, ServerMessage, WorkspaceOperation,
};

const READ_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// One complete connection establishment budget: TCP connect, TLS, the
/// WebSocket upgrade, and the `Hello` exchange share it. A healthy daemon
/// answers in milliseconds; the bound exists so a saturated or half-dead
/// peer costs one bounded attempt rather than an unbounded wait.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Operations that walk or rebuild an entire worktree — snapshots,
/// checkouts, restores — legitimately take minutes on a large repository.
/// The daemon keeps working after the client stops waiting, so a tighter
/// bound only orphans a result that lands anyway.
const WORKTREE_REQUEST_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_BUFFERED_EVENTS_PER_RUNTIME: usize = 4096;

/// The daemon answers most requests quickly, but anything that snapshots or
/// rebuilds a worktree — checkpoint captures, worktree creation, a rewind's
/// safety snapshot and restore — is bounded by repository size, not latency.
fn request_timeout(command: &Command) -> Duration {
    match command {
        Command::Workspace { operation } => match operation {
            WorkspaceOperation::RecoverTaskWorkspace { .. }
            | WorkspaceOperation::CaptureTurn { .. }
            | WorkspaceOperation::CaptureTurnStart { .. }
            | WorkspaceOperation::CreateWorktree { .. }
            | WorkspaceOperation::CreateWorktreeFromCheckout { .. }
            | WorkspaceOperation::EnsureWorktree { .. }
            | WorkspaceOperation::RemoveWorktree { .. }
            | WorkspaceOperation::PruneWorktrees { .. }
            | WorkspaceOperation::ResetWorktree { .. }
            | WorkspaceOperation::ArchiveProjectlessWorkspace { .. }
            | WorkspaceOperation::RestoreProjectlessWorkspace { .. } => WORKTREE_REQUEST_TIMEOUT,
            _ => REQUEST_TIMEOUT,
        },
        Command::RewindSessionToMessage { .. } | Command::RetryMergeSubmitBackup { .. } => {
            WORKTREE_REQUEST_TIMEOUT
        }
        _ => REQUEST_TIMEOUT,
    }
}

enum Outgoing {
    Message(ClientMessage),
    /// Close only this connection — sent when the daemon stops answering,
    /// so a slow daemon survives for the supervisor's in-place reconnect.
    Close,
    CloseGracefully {
        deadline: Instant,
        closed: Sender<()>,
    },
    /// Ask the daemon itself to exit — only for the process owner tearing
    /// down a managed daemon it is already replacing.
    Shutdown,
}

struct ClientInner {
    boss_chat: Mutex<Option<(waku_protocol::boss_chat::ChatCursor, waku_protocol::boss::BossState)>>,
    outgoing: Sender<Outgoing>,
    /// Fire-and-forget traffic — saves and removals — queued behind
    /// interactive frames rather than ahead of them.
    bulk: Sender<ClientMessage>,
    /// The address this connection was opened against — the one a webhook
    /// URL must point at to reach the same daemon.
    address: String,
    daemon_version: String,
    daemon_commit: Option<String>,
    /// Whether the daemon can place `goddard-agent` on a session's PATH —
    /// the scoped read surface's reachability, reported in the handshake.
    agent_cli_available: bool,
    task_views_available: bool,
    /// Bounded transcript reads (`readTranscriptWindow`/`Payload`/`find`)
    /// and compact task-view payloads, reported in the handshake.
    transcript_windows_available: bool,
    landing_queue_available: bool,
    landing_receipts_available: bool,
    task_view_generation: std::sync::atomic::AtomicU64,
    pending: Mutex<HashMap<Uuid, Sender<Result<ResponsePayload, RpcError>>>>,
    sessions: Mutex<HashMap<(Uuid, Uuid), Sender<SequencedEvent>>>,
    /// Friend-session watchers: deliver every event for the session
    /// regardless of the sharer's runtime id — runtimes rotate on the
    /// friend's side and a watcher follows them all.
    session_watchers: Mutex<HashMap<Uuid, Vec<Sender<SequencedEvent>>>>,
    pending_events: Mutex<HashMap<(Uuid, Uuid), VecDeque<SequencedEvent>>>,
    task_state_subscribers: Mutex<Vec<Sender<u64>>>,
    settings_subscribers: Mutex<Vec<Sender<DaemonSettings>>>,
    friends_subscribers: Mutex<Vec<Sender<waku_protocol::friends::FriendsState>>>,
    pairing_subscribers: Mutex<Vec<Sender<waku_protocol::pairing::PairingState>>>,
    automations_subscribers: Mutex<Vec<Sender<waku_protocol::automations::AutomationsState>>>,
    /// `ReviewChanged` broadcasts — the origin URL whose QA state moved.
    review_subscribers: Mutex<Vec<Sender<String>>>,
    landing_subscribers: Mutex<Vec<Sender<(Uuid, u64)>>>,
    /// `(session_id, revoked)` — a watched friend session's stream ended.
    friend_session_closed_subscribers: Mutex<Vec<Sender<(Uuid, bool)>>>,
    /// `bossSpeechRequested` broadcasts — `(request_id, parts)` for the
    /// client's voice pipeline.
    speech_subscribers: Mutex<Vec<Sender<(Uuid, Vec<String>)>>>,
    task_terminal_subscribers: Mutex<Vec<Sender<Uuid>>>,
    wireframe_subscribers: Mutex<Vec<Sender<(Uuid, String)>>>,
    wireframe_comment_subscribers: Mutex<Vec<Sender<(Uuid, String)>>>,
    boss_browse_subscribers: Mutex<Vec<Sender<(Uuid, Uuid, String, Option<String>)>>>,
    last_sequences: Mutex<HashMap<(Uuid, Uuid), LastSequence>>,
    disconnected: AtomicBool,
}

#[derive(Clone, Copy)]
struct LastSequence {
    epoch: Uuid,
    sequence: u64,
}

/// A `TcpStream` whose blocking operations are each clamped to the time
/// left before `deadline`, so the TLS/WebSocket handshake and the daemon
/// `Hello` exchange share the caller's complete budget instead of holding
/// one timeout apiece. `disarm` clears the deadline once the connection is
/// established — the steady-state read loop then polls on the socket's own
/// configured timeout.
struct DeadlineStream {
    stream: TcpStream,
    deadline: Option<Instant>,
}

impl DeadlineStream {
    /// The budget left, `None` once disarmed. An expired deadline reads as a
    /// socket timeout so callers see an ordinary `io::Error`.
    fn budget(&self) -> io::Result<Option<Duration>> {
        match self.deadline {
            None => Ok(None),
            Some(deadline) => deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .map(Some)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Goddard daemon connection deadline expired",
                    )
                }),
        }
    }

    fn disarm(&mut self) {
        self.deadline = None;
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(timeout)
    }
}

impl io::Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(budget) = self.budget()? {
            self.stream.set_read_timeout(Some(budget))?;
        }
        self.stream.read(buf)
    }
}

impl io::Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(budget) = self.budget()? {
            self.stream.set_write_timeout(Some(budget))?;
        }
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(budget) = self.budget()? {
            self.stream.set_write_timeout(Some(budget))?;
        }
        self.stream.flush()
    }
}

/// The socket type a daemon connection runs on.
type DaemonSocket = WebSocket<MaybeTlsStream<DeadlineStream>>;

/// The time `deadline` leaves, or a timeout error once it has passed.
fn deadline_remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Goddard daemon connection deadline expired",
            )
        })
}

/// Open the daemon socket under one deadline: hostname resolution aside —
/// managed daemon addresses are IP literals that resolve inline — every
/// blocking stage (TCP connect, TLS, the WebSocket upgrade) shares the
/// caller's budget, and an interrupted handshake is resumed only while
/// budget remains.
fn connect_socket(
    url: &url::Url,
    config: WebSocketConfig,
    deadline: Instant,
) -> anyhow::Result<DaemonSocket> {
    let host = url.host().context("Goddard daemon address has no host")?;
    let port = url
        .port_or_known_default()
        .context("Goddard daemon address has no port")?;
    let mut last_error = None;
    let mut stream = None;
    // URL text brackets IPv6 literals, while socket resolution expects the
    // address itself. Resolve domains only; literal IPs already are resolved.
    let addresses = match host {
        url::Host::Domain(host) => (host, port).to_socket_addrs()?.collect::<Vec<_>>(),
        url::Host::Ipv4(ip) => vec![std::net::SocketAddr::from((ip, port))],
        url::Host::Ipv6(ip) => vec![std::net::SocketAddr::from((ip, port))],
    };
    for address in addresses {
        match TcpStream::connect_timeout(&address, deadline_remaining(deadline)?) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let stream = match stream {
        Some(stream) => stream,
        None => match last_error {
            Some(error) => return Err(error).context("could not connect to Goddard daemon"),
            None => bail!("Goddard daemon address resolved no usable address"),
        },
    };
    stream.set_nodelay(true)?;
    let stream = DeadlineStream {
        stream,
        deadline: Some(deadline),
    };
    // `client_tls_with_config` builds `ClientConfig::builder()`, which
    // panics when no process crypto provider is installed and the crate's
    // features can't pick one — this graph enables both aws-lc-rs and ring.
    // A repeat install errors benignly.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    // Socket timeouts turn a stalled handshake step into a `WouldBlock` —
    // `Interrupted` — resumable while the deadline still has budget, so the
    // exchange can never outlive it no matter how the peer dribbles.
    let mut attempt = tungstenite::client_tls_with_config(url.as_str(), stream, Some(config), None);
    loop {
        attempt = match attempt {
            Ok((socket, _)) => return Ok(socket),
            Err(HandshakeError::Interrupted(mid)) => {
                deadline_remaining(deadline)?;
                mid.handshake()
            }
            Err(HandshakeError::Failure(error)) => {
                return Err(error).context("could not connect to Goddard daemon");
            }
        };
    }
}

/// Clear the connect deadline once the socket is established — steady-state
/// traffic polls on the socket's configured timeouts instead.
fn disarm_deadline(socket: &mut DaemonSocket) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.disarm(),
        MaybeTlsStream::Rustls(stream) => stream.sock.disarm(),
        #[allow(unreachable_patterns)]
        _ => {}
    }
}

#[derive(Clone)]
pub struct DaemonClient {
    inner: Arc<ClientInner>,
}

/// An enqueued RPC whose acknowledgement can be awaited off the UI thread.
/// Dropping it releases the waiter; it does not cancel accepted daemon work.
pub struct PendingRequest {
    request_id: Uuid,
    response: Receiver<Result<ResponsePayload, RpcError>>,
    deadline: Option<Instant>,
    inner: std::sync::Weak<ClientInner>,
}

impl PendingRequest {
    pub fn wait(self) -> anyhow::Result<ResponsePayload> {
        let outcome = match self.deadline {
            Some(deadline) => self
                .response
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| anyhow!("timed out waiting for Goddard daemon: {error}"))?,
            None => self
                .response
                .recv()
                .map_err(|error| anyhow!("Goddard daemon connection closed: {error}"))?,
        };
        outcome.map_err(anyhow::Error::new)
    }
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner.pending.lock().remove(&self.request_id);
        }
    }
}

impl DaemonClient {
    pub fn set_task_view(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        detail: bool,
    ) -> anyhow::Result<()> {
        self.set_task_view_payloads(
            session_id,
            runtime_id,
            detail,
            waku_protocol::transcript::TaskViewPayloadInterest::All,
        )
    }

    /// `Compact` asks the daemon to strip bulk activity fields from detail
    /// events; the caller range-reads expanded payloads instead. Ignored by
    /// daemons predating transcript windows — they see the legacy shape.
    pub fn set_task_view_payloads(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        detail: bool,
        payloads: waku_protocol::transcript::TaskViewPayloadInterest,
    ) -> anyhow::Result<()> {
        if !self.task_views_available() {
            return Ok(());
        }
        let generation = self
            .inner
            .task_view_generation
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        match self.request(
            session_id,
            runtime_id,
            Command::SetTaskView {
                detail,
                generation,
                payloads,
            },
        )? {
            ResponsePayload::Ack => Ok(()),
            _ => bail!("invalid task-view acknowledgement"),
        }
    }

    pub fn task_views_available(&self) -> bool {
        self.inner.task_views_available
    }

    /// Whether the connected daemon serves bounded transcript windows,
    /// payload ranges, and daemon-side find (`readTranscriptWindow` et al.).
    pub fn landing_queue_available(&self) -> bool {
        self.inner.landing_queue_available
    }

    pub fn landing_receipts_available(&self) -> bool {
        self.inner.landing_receipts_available
    }

    pub fn subscribe_landing_queue(&self) -> Receiver<(Uuid, u64)> {
        let (sender, receiver) = unbounded();
        self.inner.landing_subscribers.lock().push(sender);
        receiver
    }

    pub fn transcript_windows_available(&self) -> bool {
        self.inner.transcript_windows_available
    }

    /// One bounded slice of the flattened transcript — the task-open,
    /// history-page, and search-reveal read. Retry stale pages with a fresh
    /// cursor instead of requesting the whole session.
    pub fn read_transcript_window(
        &self,
        request: waku_protocol::transcript::TranscriptWindowRequest,
    ) -> anyhow::Result<waku_protocol::transcript::TranscriptWindow> {
        match self.request(
            Uuid::nil(),
            Uuid::nil(),
            Command::ReadTranscriptWindow { request },
        )? {
            ResponsePayload::TranscriptWindow { window } => Ok(window),
            _ => bail!("invalid transcript-window response"),
        }
    }

    /// Range-read one lazy transcript field — a message body's continuation
    /// or an activity's bulk payload.
    pub fn read_transcript_payload(
        &self,
        request: waku_protocol::transcript::TranscriptPayloadRequest,
    ) -> anyhow::Result<waku_protocol::transcript::TranscriptPayload> {
        match self.request(
            Uuid::nil(),
            Uuid::nil(),
            Command::ReadTranscriptPayload { request },
        )? {
            ResponsePayload::TranscriptPayload { payload } => Ok(payload),
            _ => bail!("invalid transcript-payload response"),
        }
    }

    /// Daemon-side occurrence search over the whole retained transcript —
    /// conversation bodies and lazy tool fields — without paging history.
    pub fn find_transcript(
        &self,
        request: waku_protocol::transcript::TranscriptFindRequest,
    ) -> anyhow::Result<waku_protocol::transcript::TranscriptFindResult> {
        match self.request(
            Uuid::nil(),
            Uuid::nil(),
            Command::FindTranscript { request },
        )? {
            ResponsePayload::TranscriptFind { result } => Ok(result),
            _ => bail!("invalid transcript-find response"),
        }
    }

    pub fn connect(address: &str, token: String) -> anyhow::Result<Self> {
        Self::connect_with_resume(address, token, Vec::new())
    }

    pub fn connect_with_resume(
        address: &str,
        token: String,
        resume_from: Vec<ReplayCursor>,
    ) -> anyhow::Result<Self> {
        Self::connect_before(
            address,
            token,
            resume_from,
            Instant::now() + CONNECT_TIMEOUT,
        )
    }

    /// Connect under a caller-owned deadline covering the whole
    /// establishment phase — resolution aside, every blocking stage shares
    /// it: TCP connect, TLS, the WebSocket upgrade, and the `Hello`
    /// exchange.
    pub fn connect_before(
        address: &str,
        token: String,
        resume_from: Vec<ReplayCursor>,
        deadline: Instant,
    ) -> anyhow::Result<Self> {
        let last_sequences = resume_from
            .iter()
            .map(|cursor| {
                (
                    (cursor.session_id, cursor.runtime_id),
                    LastSequence {
                        epoch: cursor.epoch,
                        sequence: cursor.sequence,
                    },
                )
            })
            .collect();
        let (mut socket, hello) = open_connection(address, token, resume_from, deadline)?;
        let (
            daemon_version,
            daemon_commit,
            agent_cli_available,
            task_views_available,
            transcript_windows_available,
            landing_queue_available,
            landing_receipts_available,
        ) = match hello {
            ServerMessage::Hello {
                protocol_version,
                daemon_version,
                daemon_commit,
                agent_cli_available,
                task_views_available,
                transcript_windows_available,
                landing_queue_available,
                landing_receipts_available,
            } if protocol_version == PROTOCOL_VERSION => (
                daemon_version,
                daemon_commit,
                agent_cli_available,
                task_views_available,
                transcript_windows_available,
                landing_queue_available,
                landing_receipts_available,
            ),
            ServerMessage::Hello {
                protocol_version, ..
            } => bail!(
                "daemon protocol {protocol_version} does not match desktop protocol {PROTOCOL_VERSION}; press b + enter in the dev watcher, or quit the foreign daemon and relaunch Goddard"
            ),
            ServerMessage::Rejected { message } => bail!("daemon rejected connection: {message}"),
            other => bail!("daemon sent an invalid handshake response: {other:?}"),
        };
        disarm_deadline(&mut socket);
        set_client_read_timeout(&mut socket, Some(READ_POLL_INTERVAL))?;

        let (outgoing, outgoing_rx) = unbounded();
        let (bulk, bulk_rx) = unbounded();
        let inner = Arc::new(ClientInner {
            outgoing,
            bulk,
            address: address.to_owned(),
            daemon_version,
            daemon_commit,
            agent_cli_available,
            task_views_available,
            transcript_windows_available,
            landing_queue_available,
            landing_receipts_available,
            task_view_generation: std::sync::atomic::AtomicU64::new(0),
            boss_chat: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            session_watchers: Mutex::new(HashMap::new()),
            pending_events: Mutex::new(HashMap::new()),
            task_state_subscribers: Mutex::new(Vec::new()),
            settings_subscribers: Mutex::new(Vec::new()),
            friends_subscribers: Mutex::new(Vec::new()),
            pairing_subscribers: Mutex::new(Vec::new()),
            automations_subscribers: Mutex::new(Vec::new()),
            review_subscribers: Mutex::new(Vec::new()),
            landing_subscribers: Mutex::new(Vec::new()),
            friend_session_closed_subscribers: Mutex::new(Vec::new()),
            speech_subscribers: Mutex::new(Vec::new()),
            task_terminal_subscribers: Mutex::new(Vec::new()),
            wireframe_subscribers: Mutex::new(Vec::new()),
            wireframe_comment_subscribers: Mutex::new(Vec::new()),
            boss_browse_subscribers: Mutex::new(Vec::new()),
            last_sequences: Mutex::new(last_sequences),
            disconnected: AtomicBool::new(false),
        });
        // The reader holds a `Weak` so dropping every client handle —
        // including a probe client that was never asked to shut down —
        // ends the loop instead of leaving a 25ms-poll thread orphaned on
        // a live socket.
        let thread_inner = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("goddard-daemon-client".into())
            .spawn(move || run_client(socket, outgoing_rx, bulk_rx, thread_inner))
            .context("could not start Goddard daemon client thread")?;
        Ok(Self { inner })
    }

    /// The address this client connected to — `ws://`/`wss://` URL or a
    /// bare `host:port`, exactly as passed to [`connect`]. Plain-HTTP routes
    /// on the daemon (automation webhooks) share the same port.
    ///
    /// [`connect`]: Self::connect
    pub fn address(&self) -> &str {
        &self.inner.address
    }

    /// The version the connected daemon reported in the hello handshake.
    pub fn daemon_version(&self) -> &str {
        &self.inner.daemon_version
    }

    /// The commit the connected daemon was built from, when it reported one.
    pub fn daemon_commit(&self) -> Option<&str> {
        self.inner.daemon_commit.as_deref()
    }

    /// Whether the daemon can inject the `goddard-agent` CLI into sessions —
    /// false on hosts provisioned with the daemon alone, where the scoped
    /// read surface has nothing behind it.
    pub fn agent_cli_available(&self) -> bool {
        self.inner.agent_cli_available
    }

    pub fn subscribe(&self, session_id: Uuid, runtime_id: Uuid) -> Receiver<SequencedEvent> {
        let (events, receiver) = unbounded();
        let key = (session_id, runtime_id);
        let mut sessions = self.inner.sessions.lock();
        sessions.insert(key, events.clone());
        // Keep the subscription lock while draining the pre-subscription
        // replay queue. The socket thread takes these locks in the same order,
        // so a new live event cannot overtake older replayed events here.
        if let Some(buffered) = self.inner.pending_events.lock().remove(&key) {
            for event in buffered {
                let _ = events.send(event);
            }
        }
        receiver
    }

    /// Every event for `session_id` under any runtime — the watch side of
    /// a friend's shared session, where the sharer's runtime ids are
    /// foreign and rotate on reconnect.
    pub fn subscribe_session_events(&self, session_id: Uuid) -> Receiver<SequencedEvent> {
        let (events, receiver) = unbounded();
        self.inner
            .session_watchers
            .lock()
            .entry(session_id)
            .or_default()
            .push(events);
        receiver
    }

    /// Whether two handles send through the same WebSocket connection.
    ///
    /// The daemon supervisor publishes replacement clients after a managed
    /// restart. Runtime adapters use this identity check to ignore the
    /// subscription's initial snapshot and wait for an actual replacement.
    pub fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    pub fn is_disconnected(&self) -> bool {
        self.inner.disconnected.load(Ordering::Acquire)
    }

    /// Cheap liveness check: any daemon reply — even an error — proves the
    /// request pipeline is answering. `false` means the daemon is gone or
    /// unresponsive.
    pub fn probe(&self, timeout: Duration) -> bool {
        if self.inner.disconnected.load(Ordering::Acquire) {
            return false;
        }
        let request_id = Uuid::new_v4();
        let (response, response_rx) = bounded(1);
        self.inner.pending.lock().insert(request_id, response);
        if self
            .inner
            .outgoing
            .send(Outgoing::Message(ClientMessage::Request(Request {
                request_id,
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::GetSettings,
            })))
            .is_err()
        {
            self.inner.pending.lock().remove(&request_id);
            return false;
        }
        match response_rx.recv_timeout(timeout) {
            // fail_connection also wakes this channel with a synthetic error.
            Ok(_) => !self.is_disconnected(),
            Err(_) => {
                self.inner.pending.lock().remove(&request_id);
                false
            }
        }
    }

    /// Mark this connection dead without waiting for the socket to notice:
    /// pending requests and event subscribers are released exactly as if the
    /// socket had closed, and the socket thread is asked to shut down. Used
    /// when the daemon stops answering while keeping the socket open. Only
    /// the connection ends — a daemon that is merely slow must not receive a
    /// shutdown it would honor, killing every provider runtime it owns.
    pub fn force_disconnect(&self) {
        fail_connection(&self.inner);
        let _ = self.inner.outgoing.send(Outgoing::Close);
    }

    /// Close this connection and wait at most `timeout` for its WebSocket
    /// closing handshake. Short-lived processes must wait before exiting,
    /// otherwise the socket thread dies without sending its Close frame.
    /// Pending requests fail immediately; the daemon keeps running.
    pub fn disconnect(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (closed, completion) = bounded(1);
        fail_connection(&self.inner);
        if self
            .inner
            .outgoing
            .send(Outgoing::CloseGracefully { deadline, closed })
            .is_ok()
        {
            let _ = completion.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }

    pub fn unsubscribe(&self, session_id: Uuid, runtime_id: Uuid) {
        self.inner.sessions.lock().remove(&(session_id, runtime_id));
    }

    pub fn subscribe_task_state(&self) -> Receiver<u64> {
        let (events, receiver) = unbounded();
        self.inner.task_state_subscribers.lock().push(events);
        receiver
    }

    /// Every `settingsChanged` the daemon broadcasts — a client edit or an
    /// agent settings write — lands here as the authoritative document.
    pub fn subscribe_settings(&self) -> Receiver<DaemonSettings> {
        let (events, receiver) = unbounded();
        self.inner.settings_subscribers.lock().push(events);
        receiver
    }

    /// Every `friendsChanged` the daemon broadcasts — requests, offers,
    /// transfer progress — lands here as the authoritative document.
    pub fn subscribe_friends(&self) -> Receiver<waku_protocol::friends::FriendsState> {
        let (events, receiver) = unbounded();
        self.inner.friends_subscribers.lock().push(events);
        receiver
    }

    /// Every `pairingChanged` the daemon broadcasts — pair requests
    /// arriving, resolving, or paired clients being revoked.
    pub fn subscribe_pairing(&self) -> Receiver<waku_protocol::pairing::PairingState> {
        let (events, receiver) = unbounded();
        self.inner.pairing_subscribers.lock().push(events);
        receiver
    }

    /// Every `automationsChanged` the daemon broadcasts — a definition edit
    /// or a run recording progress — lands here as the authoritative
    /// document.
    pub fn subscribe_automations(&self) -> Receiver<waku_protocol::automations::AutomationsState> {
        let (events, receiver) = unbounded();
        self.inner.automations_subscribers.lock().push(events);
        receiver
    }

    /// Every `reviewChanged` the daemon broadcasts — an origin URL whose
    /// QA review state moved, here or on a friend's machine. Review
    /// surfaces re-read their queue on receipt.
    pub fn subscribe_review(&self) -> Receiver<String> {
        let (events, receiver) = unbounded();
        self.inner.review_subscribers.lock().push(events);
        receiver
    }

    /// A watched friend session's stream ended — `(session_id, revoked)`.
    /// `revoked` means the friend turned sharing off or unshared; `false`
    /// is a disconnect or a deleted session.
    pub fn subscribe_friend_session_closed(&self) -> Receiver<(Uuid, bool)> {
        let (events, receiver) = unbounded();
        self.inner
            .friend_session_closed_subscribers
            .lock()
            .push(events);
        receiver
    }

    /// Every `bossSpeechRequested` broadcast — `(request_id, parts)` — the
    /// boss asking connected clients to voice an utterance. Live-only:
    /// broadcasts missed while disconnected are gone, matching the moment
    /// the boss meant to interrupt.
    pub fn subscribe_speech(&self) -> Receiver<(Uuid, Vec<String>)> {
        let (events, receiver) = unbounded();
        self.inner.speech_subscribers.lock().push(events);
        receiver
    }

    /// Live requests to open a shell for the given task.
    pub fn subscribe_task_terminals(&self) -> Receiver<Uuid> {
        let (events, receiver) = unbounded();
        self.inner.task_terminal_subscribers.lock().push(events);
        receiver
    }

    /// Live wireframe preview requests: `(session, workspace-relative path)`.
    pub fn subscribe_wireframes(&self) -> Receiver<(Uuid, String)> {
        let (events, receiver) = unbounded();
        self.inner.wireframe_subscribers.lock().push(events);
        receiver
    }

    pub fn subscribe_wireframe_comments(&self) -> Receiver<(Uuid, String)> {
        let (events, receiver) = unbounded();
        self.inner.wireframe_comment_subscribers.lock().push(events);
        receiver
    }

    /// Browse requests broadcast by the boss: `(request, session, url, title)`.
    pub fn subscribe_boss_browse(&self) -> Receiver<(Uuid, Uuid, String, Option<String>)> {
        let (events, receiver) = unbounded();
        self.inner.boss_browse_subscribers.lock().push(events);
        receiver
    }

    /// Serialized per connection so a slower page cannot overwrite a delta.
    /// Called only from background workers.
    pub fn boss_chat_state(&self, older: bool) -> anyhow::Result<waku_protocol::boss::BossState> {
        use waku_protocol::boss::{BossOperation, BossResult};
        let mut cache = self.inner.boss_chat.lock();
        let mut extend = older;
        loop {
            let cursor = cache.as_ref().map(|(cursor, _)| *cursor);
            let operation = match cursor {
                Some(cursor) if !extend => BossOperation::GetChatChanges { cursor },
                _ => BossOperation::GetChatPage { cursor },
            };
            let ResponsePayload::Boss { result } = self.request(
                Uuid::nil(), Uuid::nil(), Command::Boss { operation },
            )? else { anyhow::bail!("unexpected Boss Chat response") };
            let BossResult::ChatPage { mut state, cursor, reset, positions, live } = result else {
                anyhow::bail!("expected Boss Chat page")
            };
            if !reset {
                let (_, previous) = cache.take().ok_or_else(|| anyhow::anyhow!("missing Boss Chat page"))?;
                merge_chat_page(&mut state, previous, positions)?;
            }
            state.chat_timeline.has_older = cursor.has_more;
            let unread_outside = cursor.has_more && state.chat_read_position
                .and_then(|p| p.first_unread)
                .is_some_and(|id| !state.chat_appearances.iter().any(|row| row.id == id));
            *cache = Some((cursor, state));
            if !unread_outside {
                // Keep all placements in the cursor cache, even when a retry
                // abandons a draft. Only project live text into its reserved
                // slot on this page. A later delta publishes the same ID.
                let mut view = cache.as_ref().unwrap().1.clone();
                for event in live {
                    if view.chat_appearances.iter().rev().any(|row| row.id == event.id)
                        && view.chat_timeline.events.insert(event.id)
                    {
                        view.chat_timeline.live.insert(event.id);
                        view.chat_events.push(event);
                    }
                }
                // Prompts and deliverables can have appearances without a
                // timeline message. Drop only slots with no backing record.
                let represented: std::collections::HashSet<_> = view.chat_prompts.iter().map(|p| p.id)
                    .chain(view.chat_events.iter().map(|e| e.id))
                    .chain(view.chat_timeline.messages.keys().copied())
                    .collect();
                view.chat_appearances.retain(|row| {
                    represented.contains(&if row.repeated_context { row.group_id } else { row.event_id })
                });
                return Ok(view);
            }
            extend = true;
        }
    }

    pub fn request(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
    ) -> anyhow::Result<ResponsePayload> {
        let timeout = request_timeout(&command);
        self.request_with_timeout(session_id, runtime_id, command, Some(timeout))
    }

    /// Like [`Self::request`] with a caller-chosen wait bound. `None` parks
    /// until the daemon answers or the connection drops — for calls that
    /// wait on a human, like `agentAsk`, where a clock can't bound the wait.
    pub fn request_with_timeout(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
        timeout: Option<Duration>,
    ) -> anyhow::Result<ResponsePayload> {
        self.begin_request_with_timeout(session_id, runtime_id, command, timeout)?
            .wait()
    }

    /// Enqueue without waiting for socket I/O or the daemon's response.
    /// The response deadline starts here, including time until `wait` runs.
    /// Keep a client handle alive while awaiting the returned request.
    pub fn begin_request(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
    ) -> anyhow::Result<PendingRequest> {
        let timeout = request_timeout(&command);
        self.begin_request_with_timeout(session_id, runtime_id, command, Some(timeout))
    }

    fn begin_request_with_timeout(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
        timeout: Option<Duration>,
    ) -> anyhow::Result<PendingRequest> {
        if self.inner.disconnected.load(Ordering::Acquire) {
            bail!("Goddard daemon is disconnected");
        }
        let background_archive = matches!(
            &command,
            Command::Workspace {
                operation: WorkspaceOperation::CaptureRef { git_ref, .. }
                    | WorkspaceOperation::CaptureCommittedRef { git_ref, .. },
            } if waku_protocol::checkpoint::is_archive_ref(git_ref)
        ) || matches!(
            &command,
            Command::Workspace {
                operation: WorkspaceOperation::InspectArchivePreview {
                    eligibility_only: true,
                    ..
                } | WorkspaceOperation::ArchiveProjectlessWorkspace { .. },
            }
        );
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let request_id = Uuid::new_v4();
        let (response, response_rx) = bounded(1);
        self.inner.pending.lock().insert(request_id, response);
        let message = ClientMessage::Request(Request {
            request_id,
            session_id,
            runtime_id,
            command,
        });
        let failed = if background_archive {
            self.inner.bulk.send(message).is_err()
        } else {
            self.inner
                .outgoing
                .send(Outgoing::Message(message))
                .is_err()
        };
        if failed {
            self.inner.pending.lock().remove(&request_id);
            bail!("Goddard daemon connection is closed");
        }
        Ok(PendingRequest {
            request_id,
            response: response_rx,
            deadline,
            inner: Arc::downgrade(&self.inner),
        })
    }

    pub fn notify(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
    ) -> anyhow::Result<()> {
        if self.inner.disconnected.load(Ordering::Acquire) {
            bail!("Goddard daemon is disconnected");
        }
        // A concrete runtime's controls share request ordering: a later
        // acknowledged prompt must not overtake Stop, Close or a response.
        // Background polling may lag without changing lifecycle state.
        let ordered = !runtime_id.is_nil() && !matches!(command, Command::RefreshBackgroundWork);
        let message = ClientMessage::Request(Request {
            // Notifications still allocate no response/cache entry.
            request_id: Uuid::nil(),
            session_id,
            runtime_id,
            command,
        });
        let failed = if ordered {
            self.inner
                .outgoing
                .send(Outgoing::Message(message))
                .is_err()
        } else {
            self.inner.bulk.send(message).is_err()
        };
        if failed {
            bail!("Goddard daemon connection is closed");
        }
        Ok(())
    }

    pub fn last_sequences(&self) -> Vec<ReplayCursor> {
        self.inner
            .last_sequences
            .lock()
            .iter()
            .map(|(&(session_id, runtime_id), cursor)| ReplayCursor {
                session_id,
                runtime_id,
                epoch: cursor.epoch,
                sequence: cursor.sequence,
            })
            .collect()
    }

    pub fn shutdown(&self) {
        let _ = self.inner.outgoing.send(Outgoing::Shutdown);
    }
}

/// The terminal answer to a `PairRequest` — what the daemon's owner
/// decided about this device.
#[derive(Clone, Debug)]
pub enum PairReply {
    /// Approved; `token` authenticates a normal `DaemonClient::connect`,
    /// `daemon_name` labels the remote host.
    Granted {
        token: String,
        daemon_name: String,
    },
    Declined {
        message: String,
    },
}

/// Ask the daemon at `address` for a client token on this device's
/// behalf. Opens a short-lived socket, sends the pre-hello `PairRequest`,
/// and parks until the owner decides — `timeout` bounds the wait locally;
/// the daemon also expires unanswered requests on its own clock.
pub fn pair(address: &str, device_name: &str, timeout: Duration) -> anyhow::Result<PairReply> {
    let url = daemon_url(address)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WIRE_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WIRE_MESSAGE_BYTES));
    let mut socket = connect_socket(&url, config, Instant::now() + CONNECT_TIMEOUT)
        .context("could not connect to Goddard daemon")?;
    // The connect deadline covered establishment only — the approval wait
    // below is bounded by `timeout` instead.
    disarm_deadline(&mut socket);
    write_json(
        &mut socket,
        &ClientMessage::PairRequest {
            protocol_version: PROTOCOL_VERSION,
            device_name: device_name.to_string(),
        },
    )?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            bail!("pair request timed out waiting for approval");
        }
        set_client_read_timeout(&mut socket, Some(remaining.min(READ_POLL_INTERVAL * 200)))?;
        match socket.read() {
            Ok(Message::Text(text)) => {
                let message: ServerMessage = serde_json::from_str(text.as_ref())?;
                match message {
                    ServerMessage::PairPending => {}
                    ServerMessage::PairGranted { token, daemon_name } => {
                        return Ok(PairReply::Granted { token, daemon_name });
                    }
                    ServerMessage::PairDeclined { message } => {
                        return Ok(PairReply::Declined { message });
                    }
                    ServerMessage::Rejected { message } => {
                        bail!("daemon rejected pair request: {message}")
                    }
                    other => bail!("daemon sent an invalid pairing response: {other:?}"),
                }
            }
            Ok(Message::Ping(_)) => {
                let _ = socket.flush();
            }
            Ok(Message::Close(_)) => bail!("daemon closed during pairing"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if retryable_io(&error) => {}
            Err(error) => return Err(error).context("pair request failed"),
        }
    }
}

fn open_connection(
    address: &str,
    token: String,
    resume_from: Vec<ReplayCursor>,
    deadline: Instant,
) -> anyhow::Result<(DaemonSocket, ServerMessage)> {
    let url = daemon_url(address)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WIRE_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WIRE_MESSAGE_BYTES));
    let mut socket = connect_socket(&url, config, deadline)?;
    write_json(
        &mut socket,
        &ClientMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            token,
            client_id: Uuid::new_v4(),
            resume_from,
        },
    )?;
    let hello = read_server_message(&mut socket)?;
    Ok((socket, hello))
}

/// Both phases must use the same owner socket. Dropping it releases an
/// uncommitted fence, including on timeout or an unexpected response.
pub(crate) fn request_idle_shutdown(
    address: &str,
    token: String,
    deadline: Instant,
) -> anyhow::Result<bool> {
    let (mut socket, hello) = open_connection(address, token, Vec::new(), deadline)?;
    anyhow::ensure!(
        matches!(
            hello,
            ServerMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                ..
            }
        ),
        "invalid idle shutdown handshake"
    );
    let prepare = Uuid::new_v4();
    write_json(
        &mut socket,
        &ClientMessage::PrepareIdleShutdown {
            request_id: prepare,
        },
    )?;
    let ServerMessage::IdleShutdown {
        request_id,
        fence,
        committed: false,
    } = read_server_message(&mut socket)?
    else {
        bail!("unexpected idle shutdown response");
    };
    anyhow::ensure!(request_id == prepare, "mismatched idle shutdown response");
    let Some(fence) = fence else { return Ok(false) };
    let commit = Uuid::new_v4();
    write_json(
        &mut socket,
        &ClientMessage::CommitIdleShutdown {
            request_id: commit,
            fence,
        },
    )?;
    Ok(matches!(read_server_message(&mut socket)?,
        ServerMessage::IdleShutdown { request_id, fence: Some(confirmed), committed: true }
        if request_id == commit && confirmed == fence))
}

fn daemon_url(address: &str) -> anyhow::Result<url::Url> {
    let normalized = if address.starts_with("ws://") || address.starts_with("wss://") {
        address.to_owned()
    } else {
        format!("ws://{address}")
    };
    let mut url = url::Url::parse(&normalized).context("Goddard daemon address is invalid")?;
    url.set_path("/v1");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// The next queued frame to write: interactive traffic first, then bulk.
/// Checking interactive on every call means a request enqueued mid-burst
/// waits at most one bulk frame — never a whole drain of queued saves.
fn next_outgoing(
    outgoing: &Receiver<Outgoing>,
    bulk: &Receiver<ClientMessage>,
) -> Option<Outgoing> {
    outgoing
        .try_recv()
        .ok()
        .or_else(|| bulk.try_recv().ok().map(Outgoing::Message))
}

fn run_client(
    mut socket: DaemonSocket,
    outgoing: Receiver<Outgoing>,
    bulk: Receiver<ClientMessage>,
    weak_inner: std::sync::Weak<ClientInner>,
) {
    'connection: loop {
        let Some(inner) = weak_inner.upgrade() else {
            close_socket(&mut socket, Instant::now() + Duration::from_millis(250));
            break;
        };
        while let Some(message) = next_outgoing(&outgoing, &bulk) {
            match message {
                Outgoing::Message(message) => {
                    if write_json(&mut socket, &message).is_err() {
                        crate::process::log_transport_failure("socket write failed");
                        break 'connection;
                    }
                }
                Outgoing::Close => {
                    let _ = socket.close(None);
                    break 'connection;
                }
                Outgoing::CloseGracefully { deadline, closed } => {
                    close_socket(&mut socket, deadline);
                    let _ = closed.send(());
                    break 'connection;
                }
                Outgoing::Shutdown => {
                    let _ = write_json(&mut socket, &ClientMessage::Shutdown);
                    let _ = socket.flush();
                    break 'connection;
                }
            }
        }

        match socket.read() {
            Ok(Message::Text(text)) => {
                let Ok(message) = serde_json::from_str::<ServerMessage>(text.as_ref()) else {
                    continue;
                };
                match message {
                    ServerMessage::Response {
                        request_id,
                        outcome,
                    } => {
                        if let Some(pending) = inner.pending.lock().remove(&request_id) {
                            let result = match outcome {
                                ResponseOutcome::Ok { payload } => Ok(payload),
                                ResponseOutcome::Error { error } => Err(error),
                            };
                            let _ = pending.send(result);
                        }
                    }
                    ServerMessage::Event(event) => {
                        let should_deliver = {
                            let mut sequences = inner.last_sequences.lock();
                            let previous = sequences
                                .entry((event.session_id, event.runtime_id))
                                .or_insert(LastSequence {
                                    epoch: event.epoch,
                                    sequence: 0,
                                });
                            if previous.epoch == event.epoch && event.sequence <= previous.sequence
                            {
                                false
                            } else {
                                previous.epoch = event.epoch;
                                previous.sequence = event.sequence;
                                true
                            }
                        };
                        if should_deliver {
                            if let Some(watchers) =
                                inner.session_watchers.lock().get_mut(&event.session_id)
                            {
                                watchers.retain(|watcher| watcher.send(event.clone()).is_ok());
                            }
                            let key = (event.session_id, event.runtime_id);
                            let sessions = inner.sessions.lock();
                            if let Some(events) = sessions.get(&key) {
                                let _ = events.send(event);
                            } else {
                                let mut pending = inner.pending_events.lock();
                                let buffered = pending.entry(key).or_default();
                                buffered.push_back(event);
                                while buffered.len() > MAX_BUFFERED_EVENTS_PER_RUNTIME {
                                    buffered.pop_front();
                                }
                            }
                        }
                    }
                    ServerMessage::TaskStateChanged { revision } => {
                        inner
                            .task_state_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(revision).is_ok());
                    }
                    ServerMessage::SettingsChanged { settings } => {
                        inner
                            .settings_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(settings.clone()).is_ok());
                    }
                    ServerMessage::FriendsChanged { state } => {
                        inner
                            .friends_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(state.clone()).is_ok());
                    }
                    ServerMessage::PairingChanged { state } => {
                        inner
                            .pairing_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(state.clone()).is_ok());
                    }
                    ServerMessage::AutomationsChanged { state } => {
                        inner
                            .automations_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(state.clone()).is_ok());
                    }
                    ServerMessage::LandingQueueChanged { queue_id, revision } => {
                        inner
                            .landing_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send((queue_id, revision)).is_ok());
                    }
                    ServerMessage::ReviewChanged { origin_url } => {
                        inner
                            .review_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(origin_url.clone()).is_ok());
                    }
                    ServerMessage::BossSpeechRequested { request_id, parts } => {
                        inner.speech_subscribers.lock().retain(|subscriber| {
                            subscriber.send((request_id, parts.clone())).is_ok()
                        });
                    }
                    ServerMessage::TaskTerminalRequested { session_id } => {
                        inner
                            .task_terminal_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send(session_id).is_ok());
                    }
                    ServerMessage::WireframePreviewRequested { session_id, path } => {
                        inner.wireframe_subscribers.lock().retain(|subscriber| {
                            subscriber.send((session_id, path.clone())).is_ok()
                        });
                    }
                    ServerMessage::WireframeCommentsChanged {
                        session_id,
                        document,
                    } => {
                        inner
                            .wireframe_comment_subscribers
                            .lock()
                            .retain(|subscriber| {
                                subscriber.send((session_id, document.clone())).is_ok()
                            });
                    }
                    ServerMessage::BossBrowseRequested {
                        request_id,
                        session_id,
                        url,
                        title,
                    } => {
                        inner.boss_browse_subscribers.lock().retain(|subscriber| {
                            subscriber
                                .send((request_id, session_id, url.clone(), title.clone()))
                                .is_ok()
                        });
                    }
                    ServerMessage::FriendSessionClosed {
                        session_id,
                        revoked,
                    } => {
                        inner
                            .friend_session_closed_subscribers
                            .lock()
                            .retain(|subscriber| subscriber.send((session_id, revoked)).is_ok());
                    }
                    ServerMessage::IdleShutdown { .. } => {}
                    ServerMessage::ShuttingDown => break,
                    ServerMessage::Hello { .. }
                    | ServerMessage::Rejected { .. }
                    | ServerMessage::PairPending
                    | ServerMessage::PairGranted { .. }
                    | ServerMessage::PairDeclined { .. } => {}
                }
            }
            Ok(Message::Close(_)) => {
                crate::process::log_transport_failure("peer closed socket");
                break;
            }
            Ok(Message::Ping(_)) => {
                let _ = socket.flush();
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if retryable_io(&error) => {}
            Err(error) => {
                // Never persist frame data, URLs or credentials.
                crate::process::log_transport_failure(match error {
                    tungstenite::Error::Capacity(_) => "socket capacity exceeded",
                    tungstenite::Error::Io(_) => "socket read failed",
                    tungstenite::Error::Protocol(_) => "socket protocol error",
                    _ => "socket closed or unreadable",
                });
                break;
            }
        }
    }

    // Exiting because every handle dropped leaves no one to fail; exiting
    // because the socket died still releases its waiters and subscribers.
    if let Some(inner) = weak_inner.upgrade() {
        fail_connection(&inner);
    }
}

fn close_socket(socket: &mut DaemonSocket, deadline: Instant) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.deadline = Some(deadline),
        MaybeTlsStream::Rustls(stream) => stream.sock.deadline = Some(deadline),
        #[allow(unreachable_patterns)]
        _ => return,
    }
    if socket.close(None).is_err() {
        return;
    }
    while Instant::now() < deadline {
        match socket.read() {
            Ok(Message::Close(_)) => {
                let _ = socket.flush();
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

fn fail_connection(inner: &ClientInner) {
    inner.disconnected.store(true, Ordering::Release);
    let pending = std::mem::take(&mut *inner.pending.lock());
    for (_, response) in pending {
        let _ = response.send(Err(RpcError {
            message: "Goddard daemon disconnected".into(),
            i18n: None,
            code: None,
        }));
    }
    // Closing the desktop transport is not evidence that a daemon-owned
    // provider exited. Drop the subscription senders so runtime adapters can
    // hand off to a replacement client and ask the daemon whether the same
    // runtime still exists. Real provider exits arrive through the replayable
    // `processExited` event emitted by the daemon.
    drop(std::mem::take(&mut *inner.sessions.lock()));
    drop(std::mem::take(&mut *inner.session_watchers.lock()));
    inner.task_state_subscribers.lock().clear();
    inner.settings_subscribers.lock().clear();
    inner.friends_subscribers.lock().clear();
    inner.pairing_subscribers.lock().clear();
    inner.automations_subscribers.lock().clear();
    inner.review_subscribers.lock().clear();
    inner.friend_session_closed_subscribers.lock().clear();
    inner.speech_subscribers.lock().clear();
    inner.task_terminal_subscribers.lock().clear();
    inner.wireframe_subscribers.lock().clear();
    inner.wireframe_comment_subscribers.lock().clear();
    inner.boss_browse_subscribers.lock().clear();
}

fn set_client_read_timeout(socket: &mut DaemonSocket, timeout: Option<Duration>) -> io::Result<()> {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.set_read_timeout(timeout),
        MaybeTlsStream::Rustls(stream) => stream.sock.set_read_timeout(timeout),
        #[allow(unreachable_patterns)]
        _ => Ok(()),
    }
}

fn retryable_io(error: &io::Error) -> bool {
    retryable_error(error)
}

fn retryable_error(error: &(dyn std::error::Error + 'static)) -> bool {
    if let Some(error) = error.downcast_ref::<io::Error>() {
        if matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        ) {
            return true;
        }
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::EAGAIN)
            || error.raw_os_error() == Some(libc::EWOULDBLOCK)
        {
            return true;
        }
    }
    error.source().is_some_and(retryable_error)
}

fn write_json<S: io::Read + io::Write, T: serde::Serialize>(
    socket: &mut WebSocket<S>,
    value: &T,
) -> anyhow::Result<()> {
    let payload = serde_json::to_string(value)?;
    socket.send(Message::Text(payload.into()))?;
    Ok(())
}

fn read_server_message(socket: &mut DaemonSocket) -> anyhow::Result<ServerMessage> {
    loop {
        match socket.read()? {
            Message::Text(text) => return Ok(serde_json::from_str(text.as_ref())?),
            Message::Ping(_) => socket.flush()?,
            Message::Close(_) => bail!("Goddard daemon closed during handshake"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn concrete_runtime_controls_stay_between_admitted_prompts() {
        // Exercise the actual producers and transport selector with the I/O
        // owner paused. No socket timing can hide an overtaking control.
        let (outgoing, outgoing_rx) = unbounded();
        let (bulk, bulk_rx) = unbounded();
        let client = DaemonClient {
            inner: Arc::new(ClientInner {
                outgoing,
                bulk,
                address: "fixture".into(),
                daemon_version: "fixture".into(),
                daemon_commit: None,
                agent_cli_available: false,
                task_views_available: false,
                transcript_windows_available: false,
                landing_queue_available: false,
                landing_receipts_available: false,
                task_view_generation: std::sync::atomic::AtomicU64::new(0),
                boss_chat: Mutex::new(None),
                pending: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                session_watchers: Mutex::new(HashMap::new()),
                pending_events: Mutex::new(HashMap::new()),
                task_state_subscribers: Mutex::new(Vec::new()),
                settings_subscribers: Mutex::new(Vec::new()),
                friends_subscribers: Mutex::new(Vec::new()),
                pairing_subscribers: Mutex::new(Vec::new()),
                automations_subscribers: Mutex::new(Vec::new()),
                review_subscribers: Mutex::new(Vec::new()),
                landing_subscribers: Mutex::new(Vec::new()),
                friend_session_closed_subscribers: Mutex::new(Vec::new()),
                speech_subscribers: Mutex::new(Vec::new()),
                task_terminal_subscribers: Mutex::new(Vec::new()),
                wireframe_subscribers: Mutex::new(Vec::new()),
                wireframe_comment_subscribers: Mutex::new(Vec::new()),
                boss_browse_subscribers: Mutex::new(Vec::new()),
                last_sequences: Mutex::new(HashMap::new()),
                disconnected: AtomicBool::new(false),
            }),
        };
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        let prompt = |text: &str| Command::Prompt {
            prompt: text.into(),
            runtime_mode: None,
            turn_id: None,
            message_id: None,
            hidden: false,
            attachments: Vec::new(),
        };
        let first = client
            .begin_request(session_id, runtime_id, prompt("first"))
            .unwrap();
        client
            .notify(session_id, runtime_id, Command::Cancel)
            .unwrap();
        let second = client
            .begin_request(session_id, runtime_id, prompt("second"))
            .unwrap();
        let order: Vec<_> = (0..3)
            .map(|_| match next_outgoing(&outgoing_rx, &bulk_rx).unwrap() {
                Outgoing::Message(ClientMessage::Request(request)) => match request.command {
                    Command::Prompt { prompt, .. } => prompt,
                    Command::Cancel => "cancel".into(),
                    other => panic!("unexpected {other:?}"),
                },
                _ => panic!("unexpected transport control"),
            })
            .collect();
        assert_eq!(order, ["first", "cancel", "second"]);
        assert_eq!(client.inner.pending.lock().len(), 2);
        drop((first, second));
        assert!(
            client.inner.pending.lock().is_empty(),
            "abandoned waiters leaked"
        );
    }

    #[test]
    fn worktree_bound_commands_get_the_longer_timeout() {
        let cwd = PathBuf::from("/tmp/waku-test");
        let session_id = Uuid::new_v4();

        for operation in [
            WorkspaceOperation::RecoverTaskWorkspace {
                session_id,
                path: None,
                restore: true,
            },
            WorkspaceOperation::CaptureTurnStart {
                cwd: cwd.clone(),
                session_id,
                turn_count: 1,
                history_generation: None,
            },
            WorkspaceOperation::CaptureTurn {
                cwd: cwd.clone(),
                session_id,
                turn_count: 1,
                identity: None,
                untouched: false,
            },
            WorkspaceOperation::CreateWorktree {
                project_path: cwd.clone(),
                name: None,
                base_ref: None,
                sync_default_branch: false,
                sync_branches: Vec::new(),
            },
            WorkspaceOperation::CreateWorktreeFromCheckout {
                project_path: cwd.clone(),
                name: None,
            },
            WorkspaceOperation::EnsureWorktree {
                project_path: cwd.clone(),
                path: cwd.clone(),
                branch: None,
                base_ref: None,
            },
            WorkspaceOperation::RemoveWorktree {
                path: cwd.clone(),
                force: false,
            },
            WorkspaceOperation::PruneWorktrees { cwd: cwd.clone() },
            WorkspaceOperation::ResetWorktree {
                path: cwd.clone(),
                base_ref: "HEAD".into(),
            },
            WorkspaceOperation::ArchiveProjectlessWorkspace { path: cwd.clone() },
            WorkspaceOperation::RestoreProjectlessWorkspace { path: cwd.clone() },
        ] {
            assert_eq!(
                request_timeout(&Command::Workspace {
                    operation: operation.clone()
                }),
                WORKTREE_REQUEST_TIMEOUT,
                "{operation:?}"
            );
        }
        assert_eq!(
            request_timeout(&Command::RewindSessionToMessage { turn_count: 2 }),
            WORKTREE_REQUEST_TIMEOUT
        );

        // Reads and ordinary requests keep the short bound.
        assert_eq!(
            request_timeout(&Command::Workspace {
                operation: WorkspaceOperation::ListWorktrees {
                    cwd: cwd.clone(),
                    skip_status: false
                }
            }),
            REQUEST_TIMEOUT
        );
        assert_eq!(request_timeout(&Command::AttachSession), REQUEST_TIMEOUT);
        assert_eq!(
            request_timeout(&Command::Prompt {
                runtime_mode: None,
                prompt: String::new(),
                turn_id: None,
                message_id: None,
                hidden: false,
                attachments: Vec::new(),
            }),
            REQUEST_TIMEOUT
        );
    }

    /// A stand-in daemon: accepts one WebSocket connection, answers the
    /// `Hello` handshake, and reports every later message the client sent
    /// once the socket closes.
    fn fake_daemon() -> (String, Receiver<Vec<ClientMessage>>) {
        fake_daemon_with(Reply::Silent)
    }

    #[test]
    fn a_disconnect_during_a_probe_is_not_a_reply() {
        let (address, frames) = fake_daemon_with(Reply::Drop);
        let client = DaemonClient::connect(&address, "token".into()).unwrap();
        assert!(!client.probe(Duration::from_secs(3)));
        assert!(matches!(
            frames.recv().unwrap().as_slice(),
            [ClientMessage::Request(_)]
        ));
    }

    enum Reply {
        Silent,
        Drop,
        Idle(Option<Uuid>),
    }

    #[test]
    fn automatic_restart_requires_the_daemons_connection_bound_fence() {
        for fence in [None, Some(Uuid::new_v4())] {
            let (address, frames) = fake_daemon_with(Reply::Idle(fence));
            let accepted = request_idle_shutdown(
                &address,
                "token".into(),
                Instant::now() + Duration::from_secs(3),
            )
            .unwrap();
            assert_eq!(accepted, fence.is_some());
            let frames = frames.recv_timeout(Duration::from_secs(3)).unwrap();
            match frames.as_slice() {
                [ClientMessage::PrepareIdleShutdown { .. }] => assert!(fence.is_none()),
                [
                    ClientMessage::PrepareIdleShutdown { .. },
                    ClientMessage::CommitIdleShutdown { fence: used, .. },
                ] => assert_eq!(Some(*used), fence),
                _ => panic!("unexpected shutdown sequence"),
            }
        }
    }

    fn fake_daemon_with(reply: Reply) -> (String, Receiver<Vec<ClientMessage>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (frames, frames_rx) = unbounded();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let mut seen = Vec::new();
            loop {
                match socket.read() {
                    Ok(Message::Text(text)) => {
                        let Ok(message) = serde_json::from_str::<ClientMessage>(text.as_ref())
                        else {
                            break;
                        };
                        if matches!(message, ClientMessage::Hello { .. }) {
                            write_json(
                                &mut socket,
                                &ServerMessage::Hello {
                                    protocol_version: PROTOCOL_VERSION,
                                    daemon_version: "test".into(),
                                    daemon_commit: None,
                                    agent_cli_available: false,
                                    task_views_available: false,
                                    transcript_windows_available: false,
                                    landing_queue_available: false,
                                    landing_receipts_available: false,
                                },
                            )
                            .unwrap();
                        } else {
                            if let Reply::Idle(fence) = reply {
                                let (request_id, committed) = match &message {
                                    ClientMessage::PrepareIdleShutdown { request_id } => {
                                        (*request_id, false)
                                    }
                                    ClientMessage::CommitIdleShutdown { request_id, .. } => {
                                        (*request_id, true)
                                    }
                                    _ => panic!("unexpected shutdown request"),
                                };
                                write_json(
                                    &mut socket,
                                    &ServerMessage::IdleShutdown {
                                        request_id,
                                        fence,
                                        committed,
                                    },
                                )
                                .unwrap();
                            }
                            seen.push(message);
                            if matches!(reply, Reply::Drop) {
                                break;
                            }
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            let _ = frames.send(seen);
        });
        (address, frames_rx)
    }

    /// The regression this guards: `force_disconnect` used to write a
    /// daemon-wide shutdown on the wire, so a slow-but-alive daemon honored
    /// it and killed every runtime it owned. It must close only the socket.
    #[test]
    fn force_disconnect_closes_the_connection_without_stopping_the_daemon() {
        let (address, frames) = fake_daemon();
        let client = DaemonClient::connect(&address, "token".into()).unwrap();
        client.force_disconnect();
        assert!(client.is_disconnected());
        let seen = frames
            .recv_timeout(Duration::from_secs(5))
            .expect("connection stayed open after force_disconnect");
        assert!(
            !seen
                .iter()
                .any(|message| matches!(message, ClientMessage::Shutdown)),
            "force_disconnect asked the daemon to exit: {seen:?}"
        );
    }

    /// The deliberate kill path is untouched: `shutdown` still sends the
    /// daemon-wide message `DaemonProcess::stop` relies on.
    #[test]
    fn shutdown_sends_the_daemon_shutdown_message() {
        let (address, frames) = fake_daemon();
        let client = DaemonClient::connect(&address, "token".into()).unwrap();
        client.shutdown();
        let seen = frames
            .recv_timeout(Duration::from_secs(5))
            .expect("connection stayed open after shutdown");
        assert!(
            seen.iter()
                .any(|message| matches!(message, ClientMessage::Shutdown)),
            "shutdown did not reach the daemon: {seen:?}"
        );
    }

    #[test]
    fn daemon_endpoint_accepts_addresses_and_secure_urls() {
        assert_eq!(
            daemon_url("127.0.0.1:4312").unwrap().as_str(),
            "ws://127.0.0.1:4312/v1"
        );
        assert_eq!(
            daemon_url("wss://waku.example.test/old?ignored=1")
                .unwrap()
                .as_str(),
            "wss://waku.example.test/v1"
        );
    }

    #[test]
    fn remote_daemon_connects_over_ipv6_loopback() {
        let listener = std::net::TcpListener::bind("[::1]:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let Message::Text(hello) = socket.read().unwrap() else {
                panic!("expected client hello");
            };
            assert!(matches!(
                serde_json::from_str::<ClientMessage>(&hello).unwrap(),
                ClientMessage::Hello { token, .. } if token == "ipv6-token"
            ));
            socket
                .send(Message::Text(
                    serde_json::to_string(&ServerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: false,
                        task_views_available: false,
                        transcript_windows_available: false,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                    })
                    .unwrap()
                    .into(),
                ))
                .unwrap();
            let _ = socket.read();
        });
        let result = DaemonClient::connect_before(
            &address,
            "ipv6-token".into(),
            Vec::new(),
            Instant::now() + Duration::from_secs(2),
        );
        if let Ok(client) = &result {
            client.force_disconnect();
        }
        server.join().unwrap();
        assert!(
            result.is_ok(),
            "IPv6 daemon connection failed: {:?}",
            result.err()
        );
    }

    #[test]
    fn interactive_frames_outrun_queued_bulk_saves() {
        let save = || {
            ClientMessage::Request(Request {
                request_id: Uuid::nil(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: Vec::new(),
                    sessions: Vec::new(),
                    session_tails: Vec::new(),
                },
            })
        };
        let interactive = || {
            Outgoing::Message(ClientMessage::Request(Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::AttachSession,
            }))
        };
        let (outgoing_tx, outgoing_rx) = unbounded();
        let (bulk_tx, bulk_rx) = unbounded();

        // Two saves queue first, the click arrives behind them — the
        // interactive frame still leaves first.
        bulk_tx.send(save()).unwrap();
        bulk_tx.send(save()).unwrap();
        outgoing_tx.send(interactive()).unwrap();
        let first = next_outgoing(&outgoing_rx, &bulk_rx).expect("a queued frame");
        assert!(matches!(
            first,
            Outgoing::Message(ClientMessage::Request(Request {
                command: Command::AttachSession,
                ..
            }))
        ));

        // Bulk then drains in order, re-checking interactive between frames.
        outgoing_tx.send(interactive()).unwrap();
        let second = next_outgoing(&outgoing_rx, &bulk_rx).expect("a queued frame");
        assert!(matches!(
            second,
            Outgoing::Message(ClientMessage::Request(Request {
                command: Command::AttachSession,
                ..
            }))
        ));
        let third = next_outgoing(&outgoing_rx, &bulk_rx).expect("a queued frame");
        assert!(matches!(
            third,
            Outgoing::Message(ClientMessage::Request(Request {
                command: Command::SaveTaskState { .. },
                ..
            }))
        ));
        assert!(next_outgoing(&outgoing_rx, &bulk_rx).is_some());
        assert!(next_outgoing(&outgoing_rx, &bulk_rx).is_none());
    }
}

fn merge_chat_page(
    state: &mut waku_protocol::boss::BossState,
    mut previous: waku_protocol::boss::BossState,
    positions: Vec<usize>,
) -> anyhow::Result<()> {
    anyhow::ensure!(positions.len() == state.chat_appearances.len(), "invalid chat positions");
    for (position, row) in positions.into_iter().zip(state.chat_appearances.drain(..)) {
        anyhow::ensure!(position <= previous.chat_appearances.len(), "invalid chat insertion");
        previous.chat_appearances.insert(position, row);
    }
    state.chat_appearances = previous.chat_appearances;
    macro_rules! upsert {
        ($field:ident) => {{
            let indices: HashMap<_, _> = previous.$field.iter().enumerate().map(|(i,r)|(r.id,i)).collect();
            for row in state.$field.drain(..) {
                if let Some(&i) = indices.get(&row.id) {
                    previous.$field[i] = row;
                } else {
                    previous.$field.push(row);
                }
            }
            state.$field = previous.$field;
        }}
    }
    upsert!(chat_events);
    upsert!(chat_prompts);
    upsert!(chat_requests);
    state.chat_prompts.sort_by_key(|p| p.submitted_at);
    state.chat_events.sort_by_key(|e| e.created_at);
    let mut timeline = previous.chat_timeline;
    timeline.messages.append(&mut state.chat_timeline.messages);
    timeline.notices.append(&mut state.chat_timeline.notices);
    timeline.events.append(&mut state.chat_timeline.events);
    timeline.cleared = state.chat_timeline.cleared.take().or(timeline.cleared);
    state.chat_timeline = timeline;
    Ok(())
}
