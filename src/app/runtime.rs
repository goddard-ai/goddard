use super::*;

/// Fresh submissions stay separate from a possibly retired transcript while
/// ownership is checked. The token prevents a cancelled check settling a later one.
pub(super) struct RuntimeSubmissionCheck {
    token: Uuid,
    runtime_id: Option<Uuid>,
    busy: bool,
    mode: RuntimeMode,
    workspace: waku_protocol::model::SessionWorkspace,
    environment: waku_protocol::model::SessionEnvironment,
    pub(super) retries: u8,
    deadline: Instant,
    worker: Option<gpui::Task<()>>,
    provider: ProviderKind,
    history_generation: u64,
    last_turn: Option<(Uuid, usize)>,
    project_id: Uuid,
    cwd: Option<PathBuf>,
    pub(super) submissions: VecDeque<ComposerSubmission>,
    pub(super) previews: Vec<Message>,
}

impl RuntimeSubmissionCheck {
    fn push(&mut self, mut submission: ComposerSubmission) {
        if let Some(preview) = submission.transcript_preview() {
            self.previews.push(preview);
        }
        self.submissions.push_back(submission);
    }
}

impl ComposerSubmission {
    /// Give the provisional bubble and the admitted message the same identity.
    pub(super) fn transcript_preview(&mut self) -> Option<Message> {
        if self.hidden {
            return None;
        }
        let mut message = Message::new(MessageRole::User, self.prompt.clone()).with_presentation(
            self.display_content.clone(),
            self.attachments.clone(),
            self.message_atoms.clone(),
        );
        message.id = *self.queued_id.get_or_insert(message.id);
        Some(message)
    }
}

struct SubmissionRuntime {
    runtime_id: Option<Uuid>,
    session: Box<AgentSession>,
    refresh: Option<super::transcript_window::TranscriptViewState>,
}

fn wait_for_prompt_ack(request: anyhow::Result<waku_client::PendingRequest>) -> anyhow::Result<()> {
    match request?.wait()? {
        waku_client::ResponsePayload::Ack => Ok(()),
        _ => anyhow::bail!("Goddard daemon returned an invalid prompt response"),
    }
}

fn desktop_queue_command(id: Uuid, message: Option<QueuedMessage>) -> waku_client::Command {
    waku_client::Command::SetDesktopQueuedPrompt {
        queued_message_id: id,
        message: message.map(Box::new),
    }
}

/// Keep local follow-ups across a refresh that can race with queue edits.
/// A message already in the reloaded transcript has left the queue.
pub(super) fn carry_local_follow_ups(current: Vec<QueuedMessage>, reloaded: &mut AgentSession) {
    reloaded
        .queued_messages
        .retain(QueuedMessage::is_agent_owned);
    reloaded
        .queued_messages
        .extend(current.into_iter().filter(|queued| {
            !queued.is_agent_owned()
                && !reloaded
                    .messages
                    .iter()
                    .any(|message| message.id == queued.id)
        }));
}

#[cfg(test)]
#[test]
fn refreshing_a_task_keeps_the_current_follow_up_order() {
    let mut reloaded = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let first = QueuedMessage::new("first");
    let second = QueuedMessage::new("queued after the snapshot");
    let removed = QueuedMessage::new("removed after the snapshot");
    let sent = QueuedMessage::new("already sent");
    let agent = QueuedMessage::agent("daemon prompt", None);
    reloaded.queued_messages = vec![first.clone(), removed, agent.clone()];
    let mut delivered = Message::new(MessageRole::User, &sent.content);
    delivered.id = sent.id;
    reloaded.messages.push(delivered);
    carry_local_follow_ups(vec![first.clone(), sent, second.clone()], &mut reloaded);
    assert_eq!(reloaded.queued_messages, [agent, first, second]);
}

fn check_submission_runtime(
    client: &waku_client::DaemonClient,
    session_id: Uuid,
    expected: Option<Uuid>,
    command: waku_client::Command,
) -> anyhow::Result<SubmissionRuntime> {
    let waku_client::ResponsePayload::SubmissionState {
        runtime_id,
        mut header,
        refresh,
    } = client.request_with_timeout(
        session_id,
        expected.unwrap_or_default(),
        command,
        Some(Duration::from_secs(3)),
    )?
    else {
        anyhow::bail!("Goddard daemon returned an invalid submission check");
    };
    anyhow::ensure!(
        header.id == session_id,
        "the task changed while checking the message"
    );
    let refresh = if let Some(window) = refresh {
        anyhow::ensure!(
            window.session_id == session_id
                && !window.invalid_cursor
                && !window.has_more_after
                && (!window.entries.is_empty() || window.entry_count == 0),
            "invalid latest transcript page"
        );
        let view = super::transcript_window::materialize_session(&mut header, &window);
        header.migrate_legacy_state();
        super::sessions::settle_idle_session_detail(&mut header);
        Some(view)
    } else {
        anyhow::ensure!(
            runtime_id == expected,
            "the runtime changed without a fresh page"
        );
        None
    };
    Ok(SubmissionRuntime {
        runtime_id,
        session: header,
        refresh,
    })
}

pub(super) enum PendingRuntimeOperation {
    Goal(crate::model::GoalOperation),
    Compact,
}

#[derive(Clone, Copy)]
pub(super) enum RuntimeResume {
    Loading(Option<Uuid>),
    Ready(Uuid),
    Dispatching(Uuid),
}

pub(super) const MAX_RUNTIME_ATTACH_MISSES: u8 = 4;

/// Consecutive automatic resumptions one session gets across daemon
/// restarts. The count clears when a turn completes, so a daemon that keeps
/// dying on the resumed prompt is what stops the loop — not steady work.
const MAX_RUNTIME_AUTO_RESUMES: u8 = 3;

/// How long a dispatched prompt may sit unconfirmed before the turn is
/// settled as undelivered. `driver.prompt` is fire-and-forget over the
/// daemon socket and `DriverEvent::TurnStarted` is the only acknowledgement
/// — a swallow anywhere in between (a dropped write, a wedged runtime
/// mailbox) otherwise leaves the persisted turn `Running` forever.
const UNSTARTED_TURN_TIMEOUT: Duration = Duration::from_secs(60);

fn interrupted_planning_turn_has_no_file_changes(
    session: &AgentSession,
    turn_id: Uuid,
    detail_current: bool,
) -> bool {
    detail_current
        && session.detail_loaded
        && session.phase == Some(waku_protocol::routing::SessionPhase::Planning)
        && !session.transcript_blocks.iter().any(|block| {
            block.turn_id == Some(turn_id)
                && block
                    .activities
                    .iter()
                    .any(|activity| !activity.file_changes.is_empty())
        })
}

pub(super) fn append_queued_steer_preview(
    session: &mut AgentSession,
    queued: &QueuedMessage,
) -> bool {
    if queued.hidden
        || session
            .messages
            .iter()
            .any(|message| message.id == queued.id)
    {
        return false;
    }
    let mut preview = Message::new(MessageRole::User, queued.content.clone()).with_presentation(
        queued.display_content.clone(),
        queued.attachments.clone(),
        queued.atoms.clone(),
    );
    preview.id = queued.id;
    session.messages.push(preview);
    true
}

/// Whether this queue entry is a parked steer: a steer the provider could
/// not take mid-turn waits in the follow-up queue behind a transcript
/// preview — the user message carrying the entry's id. That preview renders
/// at the transcript's end, so the entry stays out of the queue card.
pub(super) fn queued_message_is_pending_steer(
    session: &AgentSession,
    queued: &QueuedMessage,
) -> bool {
    session
        .messages
        .iter()
        .any(|message| message.id == queued.id)
}

fn matches_interrupted_turn(session: &AgentSession, turn_id: Uuid) -> bool {
    !session.is_busy()
        && session.archived_at.is_none()
        && session.turns.last().is_some_and(|turn| {
            turn.id == turn_id
                && turn.status == TurnStatus::Interrupted
                && turn.interruption == Some(waku_protocol::model::TurnInterruption::Daemon)
        })
}

/// Whether a daemon-restart loss can auto-resume this session: a live
/// provider turn was in flight and the provider session can be reloaded
/// from its persisted cursor. A `Connecting` turn the provider never
/// confirmed does not qualify — its prompt never arrived, so a bare
/// "continue" would resume nothing.
pub(super) fn session_resume_eligible(session: &AgentSession) -> bool {
    session.is_busy()
        && session.provider_cursor.is_some()
        && session
            .turns
            .last()
            .is_some_and(|turn| turn.status == TurnStatus::Running && turn.provider_turn_started)
}

/// The roster operation a submission to an expired employee becomes: a
/// hidden nudge resumes the ticket on the cause it answers, a typed
/// message parks as the dispatch envelope's next prompt. An empty prompt
/// is no operation at all — the daemon would refuse it anyway.
pub(super) fn expired_employee_operation(
    session_id: Uuid,
    submission: &ComposerSubmission,
) -> Option<waku_client::boss::BossOperation> {
    if submission.hidden {
        return Some(waku_client::boss::BossOperation::Resume { session_id });
    }
    let prompt = submission.prompt.trim().to_owned();
    if prompt.is_empty() {
        return None;
    }
    Some(waku_client::boss::BossOperation::Control {
        session_id,
        action: waku_client::boss::EmployeeControl::Prompt {
            decision_summary: None,
            prompt,
            delivery: None,
        },
    })
}

fn workspace_ack(
    workspace: &waku_client::WorkspaceClient,
    operation: waku_client::WorkspaceOperation,
) -> anyhow::Result<()> {
    match workspace.request(operation)? {
        waku_client::WorkspaceResult::Ack => Ok(()),
        _ => anyhow::bail!("the daemon returned an invalid workspace response"),
    }
}

fn workspace_has_ref(
    workspace: &waku_client::WorkspaceClient,
    cwd: &Path,
    git_ref: &str,
) -> anyhow::Result<bool> {
    match workspace.request(waku_client::WorkspaceOperation::HasRef {
        cwd: cwd.to_path_buf(),
        git_ref: git_ref.to_owned(),
    })? {
        waku_client::WorkspaceResult::Bool { value } => Ok(value),
        _ => anyhow::bail!("the daemon returned an invalid checkpoint response"),
    }
}

fn transfer_is_terminal(status: waku_client::friends::TransferStatus) -> bool {
    matches!(
        status,
        waku_client::friends::TransferStatus::Done
            | waku_client::friends::TransferStatus::Failed
            | waku_client::friends::TransferStatus::Cancelled
    )
}

/// How long a deferred binary resolution waits on the daemon's probe before
/// reporting the provider missing. A restart auto-resume submits while the
/// app's own detection pass is still in flight; the daemon resolves the CLI
/// live on each ask, so the budget only has to outlast its own startup and
/// PATH work — not the app's whole detection queue.
const PROVIDER_BINARY_WAIT: Duration = Duration::from_secs(15);
const PROVIDER_BINARY_WAIT_POLL: Duration = Duration::from_millis(250);

pub(super) fn start_driver(
    request: DriverStartRequest,
    cwd: PathBuf,
    task_registration: Option<(Project, AgentSession)>,
) -> anyhow::Result<PreparedDriver> {
    let DriverStartRequest {
        session_id,
        provider,
        binary,
        mut options,
        event_wake,
        daemon,
    } = request;
    options.binary = match binary {
        ProviderBinary::Resolved(binary) => binary,
        ProviderBinary::Probe { binary_override } => {
            probe_provider_binary(&daemon, provider, binary_override)?
        }
    };
    options.cwd = cwd;
    // Both direct and routed starts must use the task-owning host's settings,
    // not the connecting desktop's settings captured in the start request.
    let settings = daemon.settings();
    options.computer_use_enabled = crate::computer_use::resolve_enabled(
        settings.computer_use_enabled,
        settings.computer_use_experiment_enabled,
    );
    // A first prompt has only an optimistic desktop row. Register its real
    // workspace before starting the runtime: connect_remote immediately asks
    // for a task-view snapshot, which requires a daemon-owned row. Await the
    // save response here; the ordinary queued UI save cannot order this.
    let registered_session = if let Some((project, mut session)) = task_registration {
        session.provider = provider;
        session.antigravity_acp |= provider == ProviderKind::Antigravity;
        session.model.clone_from(&options.model);
        session
            .reasoning_effort
            .clone_from(&options.reasoning_effort);
        session.service_tier.clone_from(&options.service_tier);
        session.context_window.clone_from(&options.context_window);
        // Scope the acknowledged save to this task so registration can bypass bulk saves.
        let registered = match daemon.client().request(
            session_id,
            Uuid::nil(),
            waku_client::Command::SaveTaskState {
                projects: vec![project],
                live_session_ids: vec![session.id],
                sessions: vec![session],
                session_tails: Vec::new(),
            },
        )? {
            waku_client::ResponsePayload::TaskStateSaved { sessions } => sessions
                .into_iter()
                .find(|session| session.id == session_id),
            _ => None,
        }
        .ok_or_else(|| anyhow::anyhow!("the daemon did not register the task before startup"))?;
        Some(Box::new(registered.list_projection()))
    } else {
        None
    };

    let (event_tx, events) = driver::event_channel(event_wake);
    let handle = driver::start_remote(daemon, session_id, provider, options, event_tx)?;
    Ok(PreparedDriver {
        handle,
        events,
        registered_session,
        transcript_window: None,
    })
}

/// Resolve the provider CLI by asking the daemon's own probe until it
/// answers with a path or [`PROVIDER_BINARY_WAIT`] runs out. The daemon
/// resolves live on every call — the model catalog is the only cached half —
/// so an RPC failure or a CLI still being installed simply retries; a
/// provider that is still absent when the budget expires fails with the same
/// not-installed error an accept-time resolution produced.
fn probe_provider_binary(
    daemon: &waku_client::DaemonSupervisor,
    provider: ProviderKind,
    binary_override: Option<String>,
) -> anyhow::Result<PathBuf> {
    let deadline = Instant::now() + PROVIDER_BINARY_WAIT;
    loop {
        let resolved = daemon
            .client()
            .request(
                Uuid::nil(),
                Uuid::nil(),
                waku_client::Command::ProbeProvider {
                    provider,
                    binary_override: binary_override.clone(),
                    discover_models: false,
                    probe_version: false,
                },
            )
            .ok()
            .and_then(|payload| match payload {
                waku_client::ResponsePayload::ProviderProbe { probe, .. } => probe.path,
                _ => None,
            });
        if let Some(path) = resolved {
            return Ok(path);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(PROVIDER_BINARY_WAIT_POLL);
    }
    Err(anyhow::anyhow!(tr!(
        "errors.provider_not_found",
        provider = provider.display_name()
    )))
}

/// What a remote connect attempt produced: the supervisor plus, for ssh
/// hosts, the transport whose tunnel and forward keep the socket alive.
pub(super) struct RemoteDaemonLink {
    supervisor: waku_client::DaemonSupervisor,
    #[cfg(unix)]
    ssh: Option<SshLink>,
}

/// A live ssh channel: the ControlMaster-managed transport and the local
/// port its `-L` forward owns. The port must stay fixed so the supervisor's
/// reconnects keep working after the master restarts.
#[cfg(unix)]
#[derive(Clone)]
pub(super) struct SshLink {
    transport: crate::ssh::SshTransport,
    local_port: u16,
}

/// One connect attempt against a remote host: over ssh when the record has
/// a destination, direct websocket otherwise. Blocking — run on the
/// background executor. `interactive` authorizes ssh to prompt; every
/// caller that is not reacting to explicit user intent must pass `false`.
fn connect_remote_supervisor(
    host: &waku_client::persistence::RemoteHost,
    interactive: bool,
) -> anyhow::Result<RemoteDaemonLink> {
    #[cfg(unix)]
    if let Some(destination) = host.ssh_destination.as_deref() {
        let transport = crate::ssh::SshTransport::new(host.id, destination);
        let auth = if interactive {
            crate::ssh::SshAuth::Interactive
        } else {
            crate::ssh::SshAuth::Batch
        };
        let (local_port, supervisor) = transport.connect(auth)?;
        return Ok(RemoteDaemonLink {
            supervisor,
            ssh: Some(SshLink {
                transport,
                local_port,
            }),
        });
    }
    #[cfg(not(unix))]
    if host.ssh_destination.is_some() {
        anyhow::bail!("ssh remotes are not supported on this platform");
    }
    #[cfg(not(unix))]
    let _ = interactive;
    let supervisor = waku_client::DaemonSupervisor::connect(&host.address, host.token.clone())?;
    Ok(RemoteDaemonLink {
        supervisor,
        #[cfg(unix)]
        ssh: None,
    })
}

/// Backoff between background connect attempts: 5s doubling to a 5-minute
/// cap, jittered inside the top half so several saved hosts do not retry
/// in lockstep.
fn remote_retry_delay(failures: u32) -> std::time::Duration {
    const BASE_SECS: u64 = 5;
    const CAP_SECS: u64 = 300;
    let ceiling = BASE_SECS
        .saturating_mul(1_u64 << failures.saturating_sub(1).min(6))
        .min(CAP_SECS);
    let floor = ceiling / 2;
    let jitter = (Uuid::new_v4().as_u128() % u128::from((ceiling - floor).max(1))) as u64;
    std::time::Duration::from_secs(floor + jitter)
}

/// Whether a use trigger on this host upgrades the attempt to interactive —
/// only ssh remotes can prompt, and they are unix-only. On any other host a
/// trigger simply retries the connect ahead of its backoff.
fn trigger_is_interactive(host: &waku_client::persistence::RemoteHost) -> bool {
    #[cfg(unix)]
    {
        host.ssh_destination.is_some()
    }
    #[cfg(not(unix))]
    {
        let _ = host;
        false
    }
}

/// A password/passphrase request ssh is waiting on, presented as a modal.
#[cfg(unix)]
pub(super) struct SshPrompt {
    /// The prompt text ssh sent the askpass helper, e.g. `host's password:`.
    pub prompt: String,
    request: crate::ssh::SshAskpassRequest,
    /// Created by the dialog's render path, which owns a `Window`.
    pub input: Option<Entity<crate::input::TextInput>>,
}

/// Attaches to the session's runtime, hydrating a skeleton first when asked:
/// replayed and live events write transcript detail that only a loaded
/// session can persist — a skeleton's accumulation is wiped by the first
/// selection's hydration, so detail must arrive before the event stream.
/// Non-skeleton attaches stay cheap: the replay cursor arrives with the
/// session list, and one runtime reconnect must not pay a hydration per
/// session.
fn attach_driver(
    daemon: waku_client::DaemonSupervisor,
    session_id: Uuid,
    replay_cursor: Option<RuntimeEventCursor>,
    hydrate: bool,
    event_wake: smol::channel::Sender<()>,
) -> anyhow::Result<Option<PreparedDriver>> {
    let client = daemon.client();
    let transcript_window = if hydrate {
        let window = super::transcript_preload::read_latest_window(&client, session_id, None)?;
        anyhow::ensure!(
            window
                .session_header
                .as_ref()
                .is_some_and(|header| header.id == session_id)
                && (!window.entries.is_empty() || window.entry_count == 0),
            "invalid latest transcript page"
        );
        Some(window)
    } else {
        None
    };
    let replay_cursor = transcript_window
        .as_ref()
        .and_then(|window| {
            window
                .event_cursor
                .or_else(|| window.session_header.as_ref()?.runtime_event_cursor)
        })
        .or(replay_cursor);
    let response = client.request(session_id, Uuid::nil(), waku_client::Command::AttachSession)?;
    let waku_client::ResponsePayload::SessionRuntime {
        runtime_id,
        supports_steer,
        supports_user_input_actions,
    } = response
    else {
        anyhow::bail!("Goddard daemon returned an invalid runtime attachment response");
    };
    let Some(runtime_id) = runtime_id else {
        return Ok(None);
    };
    let (event_tx, events) = driver::event_channel(event_wake);
    let handle = driver::attach_remote(
        daemon,
        client,
        session_id,
        runtime_id,
        supports_steer,
        supports_user_input_actions,
        replay_cursor,
        event_tx,
    )?;
    Ok(Some(PreparedDriver {
        handle,
        events,
        registered_session: None,
        transcript_window,
    }))
}

pub(super) fn load_remote_boss_state(
    client: &waku_client::DaemonClient,
) -> Option<waku_client::boss::BossState> {
    let waku_client::ResponsePayload::Settings { settings } = client
        .request(Uuid::nil(), Uuid::nil(), waku_client::Command::GetSettings)
        .ok()?
    else {
        return None;
    };
    if !settings.boss_experiment_enabled {
        return None;
    }
    client.boss_chat_state(false).ok()
}

fn load_remote_task_state(
    client: &waku_client::DaemonClient,
) -> anyhow::Result<RemoteTaskStateSnapshot> {
    let response = client.request(
        Uuid::nil(),
        Uuid::nil(),
        waku_client::Command::LoadTaskState,
    )?;
    let waku_client::ResponsePayload::TaskState {
        projects,
        mut sessions,
        ..
    } = response
    else {
        anyhow::bail!("Goddard daemon returned an invalid task-state response");
    };
    for session in &mut sessions {
        session.detail_loaded = false;
    }
    Ok(RemoteTaskStateSnapshot { projects, sessions })
}

/// The running turn and the user message that opened it — the identity other
/// clients adopt when the daemon publishes this submission to the runtime.
pub(super) fn submitted_prompt_identity(session: &AgentSession) -> (Option<Uuid>, Option<Uuid>) {
    let Some(turn_id) = session.active_turn_id() else {
        return (None, None);
    };
    let message_id = session
        .messages
        .iter()
        .find(|message| message.turn_id == Some(turn_id) && message.role == MessageRole::User)
        .map(|message| message.id);
    (Some(turn_id), message_id)
}

/// The provider has an open, started turn — whether it is actively
/// generating the reply or parked on detached work.
pub(super) fn session_has_active_provider_turn(session: &AgentSession) -> bool {
    session.is_busy()
        && session
            .turns
            .last()
            .is_some_and(|turn| turn.status == TurnStatus::Running && turn.provider_turn_started)
}

/// Steering during assistant text generation can be acknowledged into a
/// volatile provider buffer and lost when the turn settles. Reasoning, tool
/// work, and a parked turn still have a provider step that can consume it.
pub(super) fn session_accepts_immediate_steer(session: &AgentSession) -> bool {
    session_has_active_provider_turn(session)
        && matches!(
            session.status,
            SessionStatus::Working | SessionStatus::Waiting | SessionStatus::Background
        )
        && !session
            .messages
            .iter()
            .rev()
            .find(|message| message.role == MessageRole::Assistant)
            .is_some_and(|message| message.streaming)
}

pub(super) struct DeferredSteer {
    pub turn_id: Option<Uuid>,
    pub queued_id: Uuid,
}

/// Bind requests made before turn detail arrives to the first observed turn.
/// Once bound, they can steer only that turn.
pub(super) fn take_ready_deferred_steers(
    session: &AgentSession,
    deferred: &mut VecDeque<DeferredSteer>,
    can_deliver: bool,
) -> Vec<Uuid> {
    if !session.is_busy() || session.archived_at.is_some() {
        deferred.clear();
        return Vec::new();
    }
    let turn_id = session.active_turn_id();
    deferred.retain_mut(|steer| {
        steer.turn_id = steer.turn_id.or(turn_id);
        (turn_id == steer.turn_id || (turn_id.is_none() && !session.detail_loaded))
            && (!session.detail_loaded
                || session
                    .queued_messages
                    .iter()
                    .any(|queued| queued.id == steer.queued_id && !queued.is_agent_owned()))
    });
    if !can_deliver || !session_accepts_immediate_steer(session) {
        return Vec::new();
    }
    deferred.drain(..).map(|steer| steer.queued_id).collect()
}

/// Merge the daemon's list-only session projection into the desktop catalog.
///
/// Existing rows may already contain a hydrated transcript, so only list
/// metadata is copied from the projection. Local submission preparation owns
/// transient status and timestamps until it finishes. An attached runtime
/// owns them until its own events are drained.
/// `owns` scopes deletions to the merging daemon's rows: a remote host's
/// session must never vanish because the *local* daemon's snapshot lacks it.
/// `fresh` marks a snapshot loaded over a new connection — a daemon restart
/// drops its in-memory incognito sessions from the catalog, and the client
/// holds the only copy, so they survive the merge to be re-registered. On a
/// same-daemon revision their absence means deletion, which applies as usual.
pub(super) fn merge_remote_session_catalog(
    local: &mut Vec<AgentSession>,
    remote: Vec<AgentSession>,
    owns: impl Fn(Uuid) -> bool,
    has_local_runtime: impl Fn(Uuid) -> bool,
    fresh: bool,
    preparing: &HashSet<Uuid>,
) -> Vec<Uuid> {
    let remote_ids = remote
        .iter()
        .map(|session| session.id)
        .collect::<HashSet<_>>();
    // Re-registration needs the transcript, so only detail-loaded copies
    // survive; an incognito skeleton learned from another client comes back
    // through the catalog when its owner re-pushes it.
    // First turns also exist locally before provider preparation registers
    // them with the daemon; an older snapshot cannot retire them yet.
    let survives_restart =
        |session: &AgentSession| fresh && session.incognito && session.detail_loaded;
    let removed = local
        .iter()
        .filter(|session| {
            session.has_started()
                && owns(session.id)
                && !remote_ids.contains(&session.id)
                && !survives_restart(session)
                && !preparing.contains(&session.id)
        })
        .map(|session| session.id)
        .collect::<Vec<_>>();
    local.retain(|session| {
        !session.has_started()
            || !owns(session.id)
            || remote_ids.contains(&session.id)
            || survives_restart(session)
            || preparing.contains(&session.id)
    });

    for remote in remote {
        if let Some(local) = local.iter_mut().find(|session| session.id == remote.id) {
            let preserve_local_activity =
                preparing.contains(&local.id) || has_local_runtime(local.id);
            merge_session_catalog_row(local, remote, preserve_local_activity);
        } else {
            local.push(remote);
        }
    }

    removed
}

/// `merge_remote_session_catalog` for projects. Reported rows reconcile by
/// id rather than replace-by-owner: a row still claimed to another daemon —
/// or left unclaimed while a host record was being edited — must update in
/// place instead of appending a second copy of the same project. `owns`
/// scopes deletions to the merging daemon's rows for the same reason as
/// sessions. Any surviving same-id rows collapse to one: claims can be lost
/// to older bugs and both copies describe one project.
pub(super) fn merge_remote_project_catalog(
    local: &mut Vec<Project>,
    remote: Vec<Project>,
    owns: impl Fn(Uuid) -> bool,
) {
    let remote_ids = remote
        .iter()
        .map(|project| project.id)
        .collect::<HashSet<_>>();
    local.retain(|project| !owns(project.id) || remote_ids.contains(&project.id));
    for remote in remote {
        if let Some(local) = local.iter_mut().find(|project| project.id == remote.id) {
            *local = remote;
        } else {
            local.push(remote);
        }
    }
    let mut seen = HashSet::with_capacity(local.len());
    local.retain(|project| seen.insert(project.id));
}

/// Preserve newer resident detail and list edits while installing a stored baseline.
/// Only explicitly stale detail may be replaced while still visible. A live
/// detail snapshot clears staleness, so a late read cannot overwrite that snapshot.
pub(super) fn merge_hydrated_session(
    existing: &mut AgentSession,
    mut hydrated: AgentSession,
    refresh_stale: bool,
) -> bool {
    if existing.detail_loaded && !refresh_stale {
        return false;
    }
    // Stop can race a page read and a busy catalog echo. A page that
    // still shows the very turn we stopped as running predates Stop.
    if Waku::latest_turn_was_user_stopped(existing)
        && let Some(stopped) = existing.turns.last()
        && hydrated.active_turn_id() == Some(stopped.id)
    {
        existing.status = SessionStatus::Idle;
        return false;
    }
    let columns = existing.list_projection();
    merge_session_catalog_row(&mut hydrated, columns, false);
    *existing = hydrated;
    true
}

pub(super) fn merge_session_catalog_row(
    local: &mut AgentSession,
    remote: AgentSession,
    preserve_local_activity: bool,
) {
    let mut remote = remote;
    if remote.metadata_revision < local.metadata_revision {
        waku_protocol::task_metadata::TaskMetadata::capture(local).apply(&mut remote);
        remote.updated_at = remote.updated_at.max(local.updated_at);
    }
    let configuration = waku_protocol::task_metadata::TaskMetadataEdit::capture(
        waku_protocol::task_metadata::TaskMetadataField::Configuration,
        &remote,
    );
    local.metadata_revision = local.metadata_revision.max(remote.metadata_revision);
    local.antigravity_acp |= remote.antigravity_acp;
    local.agent_rename_allowed = remote.agent_rename_allowed;
    local.title = remote.title;
    local.auto_title_is_prompt = if remote.detail_loaded {
        remote.auto_title_is_prompt
    } else {
        local.auto_title == remote.auto_title
            && (local.auto_title_is_prompt || remote.auto_title_is_prompt)
    };
    local.auto_title = remote.auto_title;
    local.project_id = remote.project_id;
    local.config_activation = local.config_activation.max(remote.config_activation);
    local.created_at = remote.created_at;
    local.last_reply_at = remote.last_reply_at;
    // A catalog request can overtake a locally applied completion event.
    if remote.history_generation > local.history_generation
        || (remote.history_generation == local.history_generation
            && remote.task_completion.is_some_and(|completion| {
                local
                    .task_completion
                    .is_none_or(|local| local.turn_count <= completion.turn_count)
            }))
    {
        local.task_completion = remote.task_completion;
    }
    local.work_activity = local.work_activity.max(remote.work_activity);
    local.archived_at = remote.archived_at;
    local.pinned_at = remote.pinned_at;
    local.dormant_at = remote.dormant_at;
    local.dormant_exempt_until = remote.dormant_exempt_until;
    local.side_chat_of = remote.side_chat_of;
    local.spawn_group_root = local.spawn_group_root.or(remote.spawn_group_root);
    local.agent_created |= remote.agent_created;
    local.boss_managed |= remote.boss_managed;
    // A hydrated session's workspace is at least as fresh as the
    // stored column the projection carries — and may hold an unsaved
    // move — so only skeletons adopt it.
    if !local.detail_loaded {
        local.workspace = remote.workspace;
    }
    if !preserve_local_activity {
        local.status = remote.status;
        local.updated_at = remote.updated_at;
    }
    configuration.apply(local);
}

#[derive(Debug)]
pub(super) struct WorkspaceRecoveryRequired;

impl std::fmt::Display for WorkspaceRecoveryRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&tr!("session.workspace_recovery_needed"))
    }
}

impl std::error::Error for WorkspaceRecoveryRequired {}

fn workspace_preparation_notice(error: &anyhow::Error) -> String {
    let detail = waku_client::redact_daemon_diagnostic(&format!("{error:#}"));
    tr!("errors.send_workspace_preparation", error = detail)
}

/// Perform blocking submission preparation on the background executor.
/// Creation eligibility is captured before the optimistic turn begins.
pub(super) fn prepare_submission(
    workspace_client: waku_client::WorkspaceClient,
    project: Project,
    workspace: SessionWorkspace,
    allow_worktree_creation: bool,
    driver_start: Option<routing::SessionStartPlan>,
    turn_route: Option<routing::TurnRoutePlan>,
    task_registration: Option<AgentSession>,
    session_id: Uuid,
    turn_count: usize,
    history_generation: u64,
    sync_default_branch: bool,
    sync_branches: Vec<String>,
    capture_checkpoints: bool,
    stage: StageReporter,
) -> anyhow::Result<PreparedSubmission> {
    let mut worktree_restored = false;
    let mut lfs_warning = None;
    // Draft intent is only permission to create a checkout for a fresh task.
    // Recover the daemon's assignment before any checkpoint or provider work.
    let workspace =
        if matches!(workspace, SessionWorkspace::NewWorktree { .. }) && !allow_worktree_creation {
            match workspace_client
                .request(waku_client::WorkspaceOperation::RecoverTaskWorkspace {
                    session_id,
                    path: None,
                    restore: false,
                })
                .map_err(|error| error.context(WorkspaceRecoveryRequired))?
            {
                waku_client::WorkspaceResult::TaskWorkspace {
                    workspace: Some(recovered),
                } if !matches!(recovered, SessionWorkspace::NewWorktree { .. }) => recovered,
                _ => return Err(WorkspaceRecoveryRequired.into()),
            }
        } else {
            workspace
        };
    let workspace = match workspace {
        SessionWorkspace::NewWorktree { base_branch } => {
            if project.is_projectless() {
                anyhow::bail!("a projectless task cannot create a Git worktree");
            }
            let created =
                match workspace_client.request(waku_client::WorkspaceOperation::CreateWorktree {
                    project_path: project.path.clone(),
                    name: None,
                    base_ref: base_branch.clone(),
                    sync_default_branch,
                    sync_branches,
                })? {
                    waku_client::WorkspaceResult::WorktreeCreated { worktree } => worktree,
                    _ => anyhow::bail!("the daemon returned an invalid worktree response"),
                };
            lfs_warning = created
                .lfs_skipped
                .then(|| tr!("session.worktree_lfs_skipped"));
            SessionWorkspace::Worktree {
                path: created.path,
                name: created.name,
                branch: None,
                base_branch,
                adopted_by: None,
                borrowed: false,
            }
        }
        SessionWorkspace::Worktree {
            path,
            name,
            branch,
            base_branch,
            adopted_by: _,
            borrowed,
        } => {
            // The directory can vanish between visits — archived tasks
            // outlive their worktrees once archive cleanup removes them.
            // The daemon no-ops while it exists, so this doubles as the
            // existence check on the daemon host. Restoration prefers the
            // worktree's branch, then the snapshot archive cleanup left,
            // then the latest checkpoint, so a continued turn lands on the
            // state the transcript shows.
            let archive_ref = checkpoint::archive_ref(session_id);
            let archived = workspace_client
                .request(waku_client::WorkspaceOperation::HasRef {
                    cwd: project.path.clone(),
                    git_ref: archive_ref.clone(),
                })
                .is_ok_and(|result| {
                    matches!(result, waku_client::WorkspaceResult::Bool { value: true })
                });
            let base_ref = if archived {
                Some(archive_ref.clone())
            } else {
                Some(checkpoint::checkpoint_ref(
                    session_id,
                    turn_count.saturating_sub(1),
                ))
            };
            let ensured =
                match workspace_client.request(waku_client::WorkspaceOperation::EnsureWorktree {
                    project_path: project.path.clone(),
                    path: path.clone(),
                    branch: branch.clone(),
                    base_ref,
                })? {
                    waku_client::WorkspaceResult::WorktreeEnsured { created, branch } => {
                        (created, branch)
                    }
                    _ => anyhow::bail!("the daemon returned an invalid worktree response"),
                };
            // The archive snapshot is single-use: once the worktree exists
            // again the ref is stale, and keeping it would shadow newer
            // checkpoints the next time the directory disappears.
            if archived {
                let _ = workspace_client.request(waku_client::WorkspaceOperation::DeleteRef {
                    cwd: project.path.clone(),
                    git_ref: archive_ref,
                });
            }
            worktree_restored = ensured.0;
            SessionWorkspace::Worktree {
                path,
                name,
                // A branch that no longer exists comes back detached; the
                // reported checkout replaces the stale persisted one.
                branch: if ensured.0 { ensured.1 } else { branch },
                base_branch,
                adopted_by: None,
                borrowed,
            }
        }
        workspace => {
            // The daemon no-ops while the directory exists, so this doubles
            // as the existence check on the daemon host — the role
            // `EnsureWorktree` plays above. Archive cleanup may have zipped
            // a projectless workspace away; restore brings it back.
            if project.has_projectless_workspace()
                && !crate::projectless::is_legacy_root_path(&project.path)
            {
                match workspace_client.request(
                    waku_client::WorkspaceOperation::RestoreProjectlessWorkspace {
                        path: project.path.clone(),
                    },
                )? {
                    waku_client::WorkspaceResult::Bool { .. } => {}
                    _ => anyhow::bail!("the daemon returned an invalid projectless response"),
                }
            }
            workspace
        }
    };
    let project_path = workspace.path().unwrap_or(&project.path);

    let task_registration = task_registration.map(|mut session| {
        session.workspace = workspace.clone();
        (project.clone(), session)
    });

    // Every turn gets its own immutable starting snapshot. Reusing the prior
    // response's ending ref would attribute branch switches or terminal edits
    // made between turns to the next response. Boss chat and incognito
    // sessions skip Git checkpoints entirely.
    let checkpoint_warning = if capture_checkpoints {
        SubmissionStage::Checkpoint.report(&stage);
        workspace_ack(
            &workspace_client,
            waku_client::WorkspaceOperation::CaptureTurnStart {
                cwd: project_path.to_path_buf(),
                session_id,
                turn_count,
                history_generation: Some(history_generation),
            },
        )
        .err()
        .map(|error| tr!("errors.capture_pre_turn_checkpoint", error = error))
    } else {
        None
    };

    // Batch Auto effort and optional model handoff judgments in one bounded
    // daemon round trip before the next prompt reaches its driver.
    if turn_route.is_some() {
        SubmissionStage::Routing.report(&stage);
    }
    let turn_route = turn_route.and_then(routing::TurnRoutePlan::evaluate);

    // Process startup can synchronously resolve executables, bind sockets,
    // and spawn children. It belongs behind the same animated preparation
    // boundary as Git work, otherwise the last spinner frame visibly freezes
    // just before Stop appears. A routed start prepends the evaluation call:
    // same boundary, one extra daemon round trip.
    let mut started_route = None;
    let driver = driver_start.map(|start| -> anyhow::Result<PreparedDriver> {
        match start {
            routing::SessionStartPlan::Direct(request) => {
                SubmissionStage::Starting.report(&stage);
                request.and_then(|request| {
                    start_driver(request, project_path.to_path_buf(), task_registration)
                })
            }
            routing::SessionStartPlan::Routed(plan) => {
                let (route, driver) =
                    plan.route_and_start(project_path.to_path_buf(), &stage, task_registration)?;
                started_route = Some(route);
                Ok(driver)
            }
        }
    });

    Ok(PreparedSubmission {
        workspace,
        checkpoint_warning,
        lfs_warning,
        worktree_restored,
        driver,
        started_route,
        turn_route,
    })
}

/// Everything a past-message resend needs after the UI accepts it.
///
/// The request owns only thread-safe snapshots. Git, provider RPCs, process
/// startup, and native transcript reads all happen in
/// [`perform_message_rewind`] on the background executor.
struct MessageRewindRequest {
    workspace_client: waku_client::WorkspaceClient,
    session_id: Uuid,
    provider: ProviderKind,
    provider_cursor: Option<ProviderResumeCursor>,
    session_title: String,
    /// Cursor has no native branch API, so its background helper needs the
    /// retained visible transcript. Other providers avoid cloning a long task
    /// on the click path entirely.
    cursor_source: Option<AgentSession>,
    project_path: PathBuf,
    retained_turn_count: usize,
    previous_turn_count: usize,
    rollback_turns: usize,
    provider_turn_count: usize,
    provider_resume_at: Option<String>,
    binary: Option<PathBuf>,
    driver: Option<DriverHandle>,
    driver_start: Option<DriverStartRequest>,
}

struct PreparedMessageRewind {
    provider_rewind_cursor: Option<ProviderResumeCursor>,
    claude_fork: Option<waku_client::provider_session::ProviderSessionFork>,
    prepared_driver: Option<PreparedDriver>,
    reset_native_session: bool,
    cleanup_error: Option<String>,
}

fn perform_message_rewind(
    mut request: MessageRewindRequest,
) -> Result<PreparedMessageRewind, String> {
    let session_id = request.session_id;
    let turn_start_ref =
        checkpoint::turn_start_ref(session_id, request.retained_turn_count.saturating_add(1));
    let retained_ref = checkpoint::checkpoint_ref(session_id, request.retained_turn_count);
    let restore_ref = if workspace_has_ref(
        &request.workspace_client,
        &request.project_path,
        &turn_start_ref,
    )
    .map_err(|error| error.to_string())?
    {
        turn_start_ref
    } else {
        retained_ref
    };
    if !workspace_has_ref(
        &request.workspace_client,
        &request.project_path,
        &restore_ref,
    )
    .map_err(|error| error.to_string())?
    {
        return Err(tr!("session.pre_turn_checkpoint_missing"));
    }

    let safety_ref = format!("refs/waku/revert-backup-{session_id}-{}", Uuid::new_v4());
    workspace_ack(
        &request.workspace_client,
        waku_client::WorkspaceOperation::CaptureRef {
            cwd: request.project_path.clone(),
            git_ref: safety_ref.clone(),
        },
    )
    .map_err(|error| tr!("errors.create_rewind_snapshot", error = error))?;
    if let Err(error) = workspace_ack(
        &request.workspace_client,
        waku_client::WorkspaceOperation::RestoreRef {
            cwd: request.project_path.clone(),
            git_ref: restore_ref.clone(),
        },
    ) {
        return Err(
            match workspace_ack(
                &request.workspace_client,
                waku_client::WorkspaceOperation::RestoreRef {
                    cwd: request.project_path.clone(),
                    git_ref: safety_ref.clone(),
                },
            ) {
                Ok(()) => {
                    let _ = workspace_ack(
                        &request.workspace_client,
                        waku_client::WorkspaceOperation::DeleteRef {
                            cwd: request.project_path.clone(),
                            git_ref: safety_ref.clone(),
                        },
                    );
                    tr!("errors.restore_checkpoint", error = error)
                }
                Err(restore_error) => tr!(
                    "errors.restore_checkpoint_and_safety",
                    error = error,
                    restore_error = restore_error,
                    safety_ref = safety_ref
                ),
            },
        );
    }

    let provider_rewind = perform_provider_rewind(&mut request);
    let (provider_rewind_cursor, claude_fork, prepared_driver) = match provider_rewind {
        Ok(rewind) => rewind,
        Err(error) => {
            return Err(
                match workspace_ack(
                    &request.workspace_client,
                    waku_client::WorkspaceOperation::RestoreRef {
                        cwd: request.project_path.clone(),
                        git_ref: safety_ref.clone(),
                    },
                ) {
                    Ok(()) => {
                        let _ = workspace_ack(
                            &request.workspace_client,
                            waku_client::WorkspaceOperation::DeleteRef {
                                cwd: request.project_path.clone(),
                                git_ref: safety_ref.clone(),
                            },
                        );
                        tr!("errors.rollback_rejected_workspace_restored", error = error)
                    }
                    Err(restore_error) => tr!(
                        "errors.rollback_and_safety_failed",
                        error = error,
                        restore_error = restore_error,
                        safety_ref = safety_ref
                    ),
                },
            );
        }
    };

    let _ = workspace_ack(
        &request.workspace_client,
        waku_client::WorkspaceOperation::DeleteRef {
            cwd: request.project_path.clone(),
            git_ref: safety_ref,
        },
    );
    let cleanup_error = workspace_ack(
        &request.workspace_client,
        waku_client::WorkspaceOperation::DeleteTurnRefsAfter {
            cwd: request.project_path.clone(),
            session_id,
            retained_turn_count: request.retained_turn_count,
            previous_turn_count: request.previous_turn_count,
        },
    )
    .err()
    .map(|error| error.to_string());

    Ok(PreparedMessageRewind {
        provider_rewind_cursor,
        claude_fork,
        prepared_driver,
        reset_native_session: request.rollback_turns > 0
            && request.retained_turn_count == 0
            && matches!(
                request.provider,
                ProviderKind::Claude
                    | ProviderKind::Copilot
                    | ProviderKind::Cursor
                    | ProviderKind::Grok
            ),
        cleanup_error,
    })
}

type ProviderRewindResult = (
    Option<ProviderResumeCursor>,
    Option<waku_client::provider_session::ProviderSessionFork>,
    Option<PreparedDriver>,
);

fn perform_provider_rewind(
    request: &mut MessageRewindRequest,
) -> anyhow::Result<ProviderRewindResult> {
    let provider = request.provider;
    let reset_native_session = request.rollback_turns > 0
        && request.retained_turn_count == 0
        && matches!(
            provider,
            ProviderKind::Claude
                | ProviderKind::Copilot
                | ProviderKind::Cursor
                | ProviderKind::Grok
        );
    if request.rollback_turns == 0 || reset_native_session {
        return Ok((None, None, None));
    }

    match provider {
        ProviderKind::Claude => {
            let Some(ProviderResumeCursor::Claude {
                session_id: native_session_id,
                ..
            }) = request.provider_cursor.as_ref()
            else {
                anyhow::bail!(tr!(
                    "errors.provider_native_cursor_unavailable",
                    provider = "Claude"
                ));
            };
            let fork = request.workspace_client.fork_provider_session(
                waku_client::provider_session::ProviderSessionForkRequest::Claude {
                    session_id: native_session_id.clone(),
                    resume_at: request.provider_resume_at.clone(),
                    turn_count: request.provider_turn_count,
                    title: tr!(
                        "session.rewind_title",
                        title = request.session_title.as_str()
                    ),
                },
            )?;
            Ok((None, Some(fork), None))
        }
        ProviderKind::OpenCode => {
            let cursor = if let Some(driver) = request.driver.as_ref() {
                driver.rollback(request.rollback_turns)?.ok_or_else(|| {
                    anyhow::anyhow!("OpenCode returned no cursor for the rewound session")
                })?
            } else {
                let Some(ProviderResumeCursor::OpenCode {
                    session_id: native_session_id,
                    ..
                }) = request.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_cursor_unavailable",
                        provider = "OpenCode"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!("errors.provider_not_found", provider = "OpenCode"))
                })?;
                request
                    .workspace_client
                    .fork_provider_session(
                        waku_client::provider_session::ProviderSessionForkRequest::OpenCode {
                            binary: binary.to_owned(),
                            session_id: native_session_id.clone(),
                            turn_count: request.provider_turn_count,
                        },
                    )?
                    .cursor
            };
            Ok((Some(cursor), None, None))
        }
        ProviderKind::Muse => {
            let cursor = if let Some(driver) = request.driver.as_ref() {
                driver.rollback(request.rollback_turns)?.ok_or_else(|| {
                    anyhow::anyhow!("Muse Code returned no cursor for the rewound session")
                })?
            } else {
                let Some(ProviderResumeCursor::Muse {
                    session_id: native_session_id,
                    ..
                }) = request.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_cursor_unavailable",
                        provider = "Muse Code"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!("errors.provider_not_found", provider = "Muse Code"))
                })?;
                request
                    .workspace_client
                    .fork_provider_session(
                        waku_client::provider_session::ProviderSessionForkRequest::Muse {
                            binary: binary.to_owned(),
                            session_id: native_session_id.clone(),
                            turn_count: request.provider_turn_count,
                        },
                    )?
                    .cursor
            };
            Ok((Some(cursor), None, None))
        }
        ProviderKind::Amp => {
            let Some(ProviderResumeCursor::Amp {
                thread_id: native_thread_id,
                fork_context,
            }) = request.provider_cursor.as_ref()
            else {
                anyhow::bail!(tr!(
                    "errors.provider_native_thread_cursor_unavailable",
                    provider = "Amp"
                ));
            };
            let binary = request.binary.as_deref().ok_or_else(|| {
                anyhow::anyhow!(tr!("errors.provider_not_found", provider = "Amp"))
            })?;
            let cursor = request
                .workspace_client
                .fork_provider_session(
                    waku_client::provider_session::ProviderSessionForkRequest::Amp {
                        binary: binary.to_owned(),
                        cwd: request.project_path.clone(),
                        thread_id: native_thread_id.clone(),
                        fork_context: fork_context.clone(),
                        turn_count: request.provider_turn_count,
                    },
                )?
                .cursor;
            Ok((Some(cursor), None, None))
        }
        ProviderKind::Cursor => {
            let source = request.cursor_source.as_ref().ok_or_else(|| {
                anyhow::anyhow!(tr!(
                    "errors.provider_waku_task_unavailable",
                    provider = "Cursor"
                ))
            })?;
            Ok((
                Some(
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::Cursor {
                                source: source.clone(),
                                turn_count: request.retained_turn_count,
                            },
                        )?
                        .cursor,
                ),
                None,
                None,
            ))
        }
        ProviderKind::Grok => {
            let Some(ProviderResumeCursor::Grok {
                session_id: native_session_id,
            }) = request.provider_cursor.as_ref()
            else {
                anyhow::bail!(tr!(
                    "errors.provider_native_cursor_unavailable",
                    provider = "Grok"
                ));
            };
            let binary = request.binary.as_deref().ok_or_else(|| {
                anyhow::anyhow!(tr!("errors.provider_not_found", provider = "Grok Build"))
            })?;
            let cursor = request
                .workspace_client
                .fork_provider_session(
                    waku_client::provider_session::ProviderSessionForkRequest::Grok {
                        binary: binary.to_owned(),
                        cwd: request.project_path.clone(),
                        session_id: native_session_id.clone(),
                        turn_count: request.provider_turn_count,
                    },
                )?
                .cursor;
            Ok((Some(cursor), None, None))
        }
        ProviderKind::Codex | ProviderKind::DeepSeek | ProviderKind::OhMyPi | ProviderKind::Pi => {
            let mut prepared_driver = None;
            let driver = if let Some(driver) = request.driver.as_ref() {
                driver.clone()
            } else {
                let start = request.driver_start.take().ok_or_else(|| {
                    anyhow::anyhow!(tr!(
                        "errors.provider_not_found",
                        provider = provider.display_name()
                    ))
                })?;
                let prepared = start_driver(start, request.project_path.clone(), None)?;
                let driver = prepared.handle.clone();
                prepared_driver = Some(prepared);
                driver
            };
            let cursor = driver.rollback(request.rollback_turns)?;
            Ok((cursor, None, prepared_driver))
        }
        ProviderKind::Copilot => {
            let Some(ProviderResumeCursor::Copilot {
                session_id: native_session_id,
            }) = request.provider_cursor.as_ref()
            else {
                anyhow::bail!(tr!(
                    "errors.provider_native_cursor_unavailable",
                    provider = "GitHub Copilot"
                ));
            };
            let binary = request.binary.as_deref().ok_or_else(|| {
                anyhow::anyhow!(tr!(
                    "errors.provider_not_found",
                    provider = "GitHub Copilot"
                ))
            })?;
            let cursor = request
                .workspace_client
                .fork_provider_session(
                    waku_client::provider_session::ProviderSessionForkRequest::Copilot {
                        binary: binary.to_owned(),
                        cwd: request.project_path.clone(),
                        session_id: native_session_id.clone(),
                        turn_count: request.provider_turn_count,
                        title: tr!(
                            "session.rewind_title",
                            title = request.session_title.as_str()
                        ),
                    },
                )?
                .cursor;
            Ok((Some(cursor), None, None))
        }
        // Unreachable through the UI, which hides rewinding for providers that
        // answer `supports_conversation_rollback` with false.
        ProviderKind::Antigravity
        | ProviderKind::Devin
        | ProviderKind::Droid
        | ProviderKind::Fx
        | ProviderKind::Goose
        | ProviderKind::Kimi => Err(anyhow::anyhow!(tr!(
            "errors.provider_turn_branching_unsupported",
            provider = provider.display_name()
        ))),
    }
}

/// Everything a response fork needs after the click has been accepted.
///
/// The session is a point-in-time snapshot: provider branching may take long
/// enough for the user to navigate elsewhere, but the resulting task must
/// still end at the response they chose. Provider RPCs, process startup,
/// native transcript I/O, and Git ref copying are all performed by
/// [`perform_response_fork`] on the background executor.
struct ResponseForkRequest {
    workspace_client: waku_client::WorkspaceClient,
    source: AgentSession,
    source_workspace_path: PathBuf,
    fork_title: String,
    turn_count: usize,
    provider_turn_count: usize,
    turns_to_remove: usize,
    binary: Option<PathBuf>,
    driver: Option<DriverHandle>,
    driver_start: Option<DriverStartRequest>,
}

fn numbered_title_suffix(title: &str) -> Option<(&str, usize)> {
    let (base, suffix) = title.rsplit_once(" (")?;
    let number = suffix.strip_suffix(')')?.parse().ok()?;
    (!base.is_empty() && number >= 2).then_some((base, number))
}

fn next_response_fork_title<'a>(
    source_title: &str,
    existing_titles: impl IntoIterator<Item = &'a str>,
) -> String {
    let existing_titles = existing_titles.into_iter().collect::<Vec<_>>();
    let base = numbered_title_suffix(source_title)
        .filter(|(base, _)| existing_titles.iter().any(|title| title == base))
        .map_or(source_title, |(base, _)| base);
    let highest_number = existing_titles
        .iter()
        .filter_map(|title| {
            if *title == base {
                Some(1)
            } else {
                numbered_title_suffix(title)
                    .filter(|(candidate_base, _)| *candidate_base == base)
                    .map(|(_, number)| number)
            }
        })
        .max()
        .unwrap_or(1);
    format!("{base} ({})", highest_number.saturating_add(1).max(2))
}

struct PreparedResponseFork {
    forked: AgentSession,
    prepared_driver: Option<PreparedDriver>,
    checkpoint_warning: Option<String>,
}

type ProviderForkResult = (
    ProviderResumeCursor,
    Option<HashMap<String, String>>,
    Option<PreparedDriver>,
);

fn fork_response_with_driver(
    request: &mut ResponseForkRequest,
) -> anyhow::Result<(ProviderResumeCursor, Option<PreparedDriver>)> {
    let provider = request.source.provider;
    let mut prepared_driver = None;
    let driver = if let Some(driver) = request.driver.as_ref() {
        driver.clone()
    } else {
        let start = request.driver_start.take().ok_or_else(|| {
            anyhow::anyhow!(tr!(
                "errors.provider_not_found",
                provider = provider.display_name()
            ))
        })?;
        let prepared = start_driver(start, request.source_workspace_path.clone(), None)?;
        let driver = prepared.handle.clone();
        prepared_driver = Some(prepared);
        driver
    };
    Ok((driver.fork(request.turns_to_remove)?, prepared_driver))
}

fn perform_response_fork(mut request: ResponseForkRequest) -> Result<PreparedResponseFork, String> {
    let provider = request.source.provider;
    let native_fork = (|| -> anyhow::Result<ProviderForkResult> {
        match provider {
            ProviderKind::Claude => {
                let ProviderResumeCursor::Claude {
                    session_id: native_session_id,
                    ..
                } = request.source.provider_cursor.as_ref().ok_or_else(|| {
                    anyhow::anyhow!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "Claude"
                    ))
                })?
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "Claude"
                    ));
                };
                let resume_at = request
                    .source
                    .turns
                    .get(request.turn_count.saturating_sub(1))
                    .and_then(|turn| turn.provider_resume_at.clone());
                let fork = request.workspace_client.fork_provider_session(
                    waku_client::provider_session::ProviderSessionForkRequest::Claude {
                        session_id: native_session_id.clone(),
                        resume_at,
                        turn_count: request.provider_turn_count,
                        title: request.fork_title.clone(),
                    },
                )?;
                Ok((fork.cursor, Some(fork.message_ids), None))
            }
            ProviderKind::Codex => {
                if !matches!(
                    request.source.provider_cursor.as_ref(),
                    Some(ProviderResumeCursor::Codex { .. })
                ) {
                    anyhow::bail!(tr!(
                        "errors.provider_native_thread_unavailable",
                        provider = "Codex"
                    ));
                }
                let (cursor, prepared_driver) = fork_response_with_driver(&mut request)?;
                Ok((cursor, None, prepared_driver))
            }
            ProviderKind::DeepSeek => {
                if !matches!(
                    request.source.provider_cursor.as_ref(),
                    Some(ProviderResumeCursor::DeepSeek { .. })
                ) {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "DeepSeek Harness"
                    ));
                }
                let (cursor, prepared_driver) = fork_response_with_driver(&mut request)?;
                Ok((cursor, None, prepared_driver))
            }
            ProviderKind::Cursor => Ok((
                request
                    .workspace_client
                    .fork_provider_session(
                        waku_client::provider_session::ProviderSessionForkRequest::Cursor {
                            source: request.source.clone(),
                            turn_count: request.turn_count,
                        },
                    )?
                    .cursor,
                None,
                None,
            )),
            ProviderKind::Amp => {
                let Some(ProviderResumeCursor::Amp {
                    thread_id: native_thread_id,
                    fork_context,
                }) = request.source.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_thread_unavailable",
                        provider = "Amp"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!("errors.provider_not_installed", provider = "Amp"))
                })?;
                Ok((
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::Amp {
                                binary: binary.to_owned(),
                                cwd: request.source_workspace_path.clone(),
                                thread_id: native_thread_id.clone(),
                                fork_context: fork_context.clone(),
                                turn_count: request.provider_turn_count,
                            },
                        )?
                        .cursor,
                    None,
                    None,
                ))
            }
            ProviderKind::OpenCode => {
                let Some(ProviderResumeCursor::OpenCode {
                    session_id: native_session_id,
                    ..
                }) = request.source.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "OpenCode"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!("errors.provider_not_installed", provider = "OpenCode"))
                })?;
                Ok((
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::OpenCode {
                                binary: binary.to_owned(),
                                session_id: native_session_id.clone(),
                                turn_count: request.provider_turn_count,
                            },
                        )?
                        .cursor,
                    None,
                    None,
                ))
            }
            ProviderKind::Grok => {
                let Some(ProviderResumeCursor::Grok {
                    session_id: native_session_id,
                }) = request.source.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "Grok"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!(
                        "errors.provider_not_installed",
                        provider = "Grok Build"
                    ))
                })?;
                Ok((
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::Grok {
                                binary: binary.to_owned(),
                                cwd: request.source_workspace_path.clone(),
                                session_id: native_session_id.clone(),
                                turn_count: request.provider_turn_count,
                            },
                        )?
                        .cursor,
                    None,
                    None,
                ))
            }
            ProviderKind::Muse => {
                let Some(ProviderResumeCursor::Muse {
                    session_id: native_session_id,
                    ..
                }) = request.source.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "Muse Code"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!("errors.provider_not_installed", provider = "Muse Code"))
                })?;
                Ok((
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::Muse {
                                binary: binary.to_owned(),
                                session_id: native_session_id.clone(),
                                turn_count: request.provider_turn_count,
                            },
                        )?
                        .cursor,
                    None,
                    None,
                ))
            }
            ProviderKind::Pi => {
                if !matches!(
                    request.source.provider_cursor.as_ref(),
                    Some(ProviderResumeCursor::Pi {
                        session_file: Some(_),
                        ..
                    })
                ) {
                    anyhow::bail!(tr!(
                        "errors.provider_session_file_unavailable",
                        provider = "Pi"
                    ));
                }
                let (cursor, prepared_driver) = fork_response_with_driver(&mut request)?;
                Ok((cursor, None, prepared_driver))
            }
            ProviderKind::OhMyPi => {
                if !matches!(
                    request.source.provider_cursor.as_ref(),
                    Some(ProviderResumeCursor::OhMyPi {
                        session_file: Some(_),
                        ..
                    })
                ) {
                    anyhow::bail!(tr!(
                        "errors.provider_session_file_unavailable",
                        provider = "Oh My Pi"
                    ));
                }
                let (cursor, prepared_driver) = fork_response_with_driver(&mut request)?;
                Ok((cursor, None, prepared_driver))
            }
            ProviderKind::Copilot => {
                let Some(ProviderResumeCursor::Copilot {
                    session_id: native_session_id,
                }) = request.source.provider_cursor.as_ref()
                else {
                    anyhow::bail!(tr!(
                        "errors.provider_native_session_unavailable",
                        provider = "GitHub Copilot"
                    ));
                };
                let binary = request.binary.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(tr!(
                        "errors.provider_not_installed",
                        provider = "GitHub Copilot"
                    ))
                })?;
                Ok((
                    request
                        .workspace_client
                        .fork_provider_session(
                            waku_client::provider_session::ProviderSessionForkRequest::Copilot {
                                binary: binary.to_owned(),
                                cwd: request.source_workspace_path.clone(),
                                session_id: native_session_id.clone(),
                                turn_count: request.provider_turn_count,
                                title: request.fork_title.clone(),
                            },
                        )?
                        .cursor,
                    None,
                    None,
                ))
            }
            // Unreachable through the UI, which hides branching for providers
            // that answer `supports_conversation_fork` with false.
            ProviderKind::Antigravity
            | ProviderKind::Devin
            | ProviderKind::Droid
            | ProviderKind::Fx
            | ProviderKind::Goose
            | ProviderKind::Kimi => {
                anyhow::bail!(tr!(
                    "errors.provider_turn_branching_unsupported",
                    provider = provider.display_name()
                ))
            }
        }
    })();
    let (provider_cursor, claude_message_ids, prepared_driver) =
        native_fork.map_err(|error| tr!("errors.fork_task", error = error))?;
    let Some(mut forked) =
        request
            .source
            .fork_through_turn(request.turn_count, provider_cursor, &request.fork_title)
    else {
        return Err(tr!("session.response_cannot_copy"));
    };
    if let Some(message_ids) = claude_message_ids {
        for turn in &mut forked.turns {
            if let Some(message_id) = turn.provider_resume_at.as_mut()
                && let Some(remapped) = message_ids.get(message_id)
            {
                *message_id = remapped.clone();
            }
        }
    }

    let fork_id = forked.id;
    for turn in &mut forked.turns {
        if let Some(checkpoint) = turn.checkpoint.as_mut() {
            checkpoint.git_ref = checkpoint::checkpoint_ref(fork_id, checkpoint.turn_count);
        }
    }
    let checkpoint_warning = workspace_ack(
        &request.workspace_client,
        waku_client::WorkspaceOperation::CopySessionRefs {
            cwd: request.source_workspace_path.clone(),
            source_session_id: request.source.id,
            target_session_id: fork_id,
            through_turn_count: request.turn_count,
        },
    )
    .err()
    .map(|error| error.to_string());

    Ok(PreparedResponseFork {
        forked,
        prepared_driver,
        checkpoint_warning,
    })
}

impl Waku {
    /// Follow one daemon's client stream and mirror its task state and
    /// settings into the merged catalog. Runs once per connected daemon —
    /// the local supervisor at launch plus one per remote host — and ends
    /// when the supervisor's client channel closes, which is how a removed
    /// host's worker stops.
    pub(super) fn start_task_state_sync(
        &self,
        key: waku_client::DaemonKey,
        supervisor: waku_client::DaemonSupervisor,
    ) {
        let clients = supervisor.subscribe_clients();
        let results = self.task_state_sync_tx.clone();
        let settings_updates = self.daemon_settings_tx.clone();
        let friends_updates = self.friends_tx.clone();
        let pairing_updates = self.pairing_tx.clone();
        let automations_updates = self.automations_tx.clone();
        let boss_updates = self.boss_tx.clone();
        let speech_updates = self.speech_tx.clone();
        let task_terminal_updates = self.task_terminal_tx.clone();
        let wireframe_updates = self.wireframe_tx.clone();
        let wireframe_comment_updates = self.wireframe_comment_tx.clone();
        let boss_browse_updates = self.boss_browse_tx.clone();
        let review_updates = self.review_tx.clone();
        let closed_updates = self.friend_session_closed_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        // Recovery reports feed the `daemon.recovery` analytics event; the
        // pump does the counting, this thread only forwards.
        let reports = supervisor.subscribe_recovery();
        let recovery_updates = self.daemon_recovery_tx.clone();
        let recovery_wake = self.event_wake_tx.clone();
        std::thread::Builder::new()
            .name(format!("waku-daemon-recovery-{key:?}"))
            .spawn(move || {
                while let Ok(report) = reports.recv() {
                    if recovery_updates.send((key, report)).is_err() {
                        return;
                    }
                    signal_event_pump(&recovery_wake);
                }
            })
            .ok();
        let statuses = supervisor.subscribe_status();
        let status_updates = self.daemon_status_tx.clone();
        let status_wake = self.event_wake_tx.clone();
        std::thread::Builder::new()
            .name(format!("waku-daemon-status-{key:?}"))
            .spawn(move || {
                while let Ok(status) = statuses.recv() {
                    if status_updates.send((key, status)).is_err() {
                        return;
                    }
                    signal_event_pump(&status_wake);
                }
            })
            .ok();
        std::thread::Builder::new()
            .name(format!("waku-task-state-sync-{key:?}"))
            .spawn(move || {
                let Ok(mut client) = clients.recv() else {
                    return;
                };
                loop {
                    while let Ok(newer) = clients.try_recv() {
                        client = newer;
                    }
                    if client.task_views_available() {
                        let _ = client.set_task_view(Uuid::nil(), Uuid::nil(), false);
                    }
                    let revisions = client.subscribe_task_state();
                    let settings = client.subscribe_settings();
                    let friends = client.subscribe_friends();
                    let pairing = client.subscribe_pairing();
                    let automations = client.subscribe_automations();
                    let review = client.subscribe_review();
                    let session_closed = client.subscribe_friend_session_closed();
                    let speech = client.subscribe_speech();
                    let task_terminals = client.subscribe_task_terminals();
                    let wireframes = client.subscribe_wireframes();
                    let wireframe_comments = client.subscribe_wireframe_comments();
                    let _ = wireframe_comment_updates.send((key, None));
                    let boss_browse = client.subscribe_boss_browse();
                    // Seed the document before broadcasts arrive — a client
                    // connecting after the last change sees no event until
                    // something mutates friends state again.
                    if let Ok(waku_client::ResponsePayload::Friends { state }) =
                        client.request(Uuid::nil(), Uuid::nil(), waku_client::Command::GetFriends)
                    {
                        if friends_updates.send(state).is_err() {
                            return;
                        }
                    }
                    if let Ok(waku_client::ResponsePayload::Pairing { state }) =
                        client.request(Uuid::nil(), Uuid::nil(), waku_client::Command::GetPairing)
                    {
                        if pairing_updates.send(state).is_err() {
                            return;
                        }
                    }
                    // Same seed-then-broadcast contract as friends: a client
                    // connecting after the last change sees nothing until
                    // the next write.
                    if let Ok(waku_client::ResponsePayload::Automations { state }) = client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::GetAutomations,
                    ) {
                        if automations_updates.send((key, state)).is_err() {
                            return;
                        }
                    }
                    if let Some(state) = load_remote_boss_state(&client) {
                        if boss_updates.send((key, state)).is_err() {
                            return;
                        }
                    }
                    let result = load_remote_task_state(&client).map_err(|error| error.to_string());
                    // Fresh connection: the daemon may have restarted and
                    // lost its in-memory incognito sessions.
                    if results.send((key, result, true)).is_err() {
                        return;
                    }
                    signal_event_pump(&event_wake);
                    let mut last_catalog_load = Instant::now();
                    client = loop {
                        crossbeam_channel::select! {
                            recv(clients) -> replacement => {
                                let Ok(mut replacement) = replacement else {
                                    return;
                                };
                                while let Ok(newer) = clients.try_recv() {
                                    replacement = newer;
                                }
                                break replacement;
                            }
                            recv(revisions) -> revision => {
                                if revision.is_err() {
                                    // Managed replacement publishes the new
                                    // client after the old socket closes. Wait
                                    // for that publication instead of exiting
                                    // the task-state sync worker permanently.
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                }
                                // Coalesce bursts across successive fetches. An isolated
                                // revision after idle still refreshes immediately.
                                const CATALOG_REFRESH_INTERVAL: Duration = Duration::from_millis(150);
                                let delay = CATALOG_REFRESH_INTERVAL.saturating_sub(last_catalog_load.elapsed());
                                if !delay.is_zero() {
                                    std::thread::sleep(delay);
                                }
                                while revisions.try_recv().is_ok() {}
                                last_catalog_load = Instant::now();
                                if let Some(state) = load_remote_boss_state(&client) {
                                    if boss_updates.send((key, state)).is_err() { return; }
                                }
                                let result = load_remote_task_state(&client)
                                    .map_err(|error| error.to_string());
                                if results.send((key, result, false)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(settings) -> settings => {
                                // A closed settings channel means the socket
                                // dropped; the client replacement above
                                // resubscribes on the next connection.
                                let Ok(settings) = settings else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if settings_updates.send((key, settings)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(friends) -> friends => {
                                let Ok(state) = friends else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if friends_updates.send(state).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(pairing) -> pairing => {
                                let Ok(state) = pairing else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if pairing_updates.send(state).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(automations) -> automations => {
                                let Ok(state) = automations else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if automations_updates.send((key, state)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(review) -> review => {
                                let Ok(origin_url) = review else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if review_updates.send((key, origin_url)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(session_closed) -> closed => {
                                let Ok(closed) = closed else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if closed_updates.send(closed).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(speech) -> request => {
                                let Ok((request_id, parts)) = request else {
                                    let Ok(replacement) = clients.recv() else {
                                        return;
                                    };
                                    break replacement;
                                };
                                if speech_updates.send((key, request_id, parts)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(task_terminals) -> request => {
                                let Ok(session_id) = request else {
                                    let Ok(replacement) = clients.recv() else { return; };
                                    break replacement;
                                };
                                if task_terminal_updates.send((key, session_id)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(wireframes) -> request => {
                                let Ok((session_id, path)) = request else {
                                    let Ok(replacement) = clients.recv() else { return; };
                                    break replacement;
                                };
                                if wireframe_updates.send((key, session_id, path)).is_err() {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                            recv(wireframe_comments) -> update => {
                                let Ok(update) = update else {
                                    let Ok(replacement) = clients.recv() else { return; };
                                    break replacement;
                                };
                                if wireframe_comment_updates.send((key, Some(update))).is_err() { return; }
                                signal_event_pump(&event_wake);
                            }
                            recv(boss_browse) -> request => {
                                let Ok((request_id, session_id, url, title)) = request else {
                                    let Ok(replacement) = clients.recv() else { return; };
                                    break replacement;
                                };
                                if boss_browse_updates
                                    .send((key, request_id, session_id, url, title))
                                    .is_err()
                                {
                                    return;
                                }
                                signal_event_pump(&event_wake);
                            }
                        }
                    };
                }
            })
            .ok();
    }

    fn drain_task_state_sync_events(&mut self, cx: &mut Context<Self>) -> bool {
        // Snapshots from several daemons interleave on one channel; keep the
        // newest per daemon rather than only the newest overall.
        let mut latest: HashMap<
            waku_client::DaemonKey,
            (Result<RemoteTaskStateSnapshot, String>, bool),
        > = HashMap::new();
        while let Ok((key, result, fresh)) = self.task_state_sync_events.try_recv() {
            // Keep the newest snapshot but OR the fresh marker: a same-daemon
            // revision that overtakes a post-reconnect load must not strip it
            // — a wrongly retained incognito session self-heals on the next
            // sync, a wrongly dropped one is lost.
            if let Some((slot, was_fresh)) = latest.get_mut(&key) {
                *slot = result;
                *was_fresh |= fresh;
            } else {
                latest.insert(key, (result, fresh));
            }
        }
        if latest.is_empty() {
            return false;
        }
        for (key, (result, fresh)) in latest {
            match result {
                Ok(snapshot) => self.apply_remote_task_state(key, snapshot, fresh, cx),
                Err(error) => {
                    eprintln!("could not refresh daemon task state: {error}");
                }
            }
        }
        true
    }

    fn drain_daemon_settings_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut latest: HashMap<waku_client::DaemonKey, waku_client::DaemonSettings> =
            HashMap::new();
        while let Ok((key, settings)) = self.daemon_settings_events.try_recv() {
            latest.insert(key, settings);
        }
        if latest.is_empty() {
            return false;
        }
        for (key, settings) in latest {
            self.apply_remote_daemon_settings(key, settings, cx);
        }
        true
    }

    /// Reachability changes update the local banner and release submissions
    /// held while a remote supervisor reconnects.
    fn drain_daemon_status_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((key, status)) = self.daemon_status_events.try_recv() {
            changed |= daemon_status_change_repaints_sidebar(
                key,
                self.local_daemon_status,
                status,
                &self.remote_hosts_seen_online,
            );
            if key == waku_client::DaemonKey::Local {
                self.local_daemon_status = status;
            } else if let waku_client::DaemonKey::Remote(host) = key
                && status == waku_client::DaemonStatus::Connected
            {
                self.resume_pending_remote_submissions(host, cx);
            }
            if status == waku_client::DaemonStatus::Connected
                && self.boss_ui.chat_viewport.desired.is_some_and(|(owner, _)| owner == key)
            {
                self.flush_boss_chat_viewport(cx);
            }
        }
        changed
    }

    /// Supervisor recovery reports. Each opens a [`DaemonRecoveryEpisode`]
    /// whose short window lets the RuntimeLost-driven resumes it causes be
    /// counted before the `daemon.recovery` event fires.
    fn drain_daemon_recovery_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((key, report)) = self.daemon_recovery_events.try_recv() {
            changed = true;
            // A new report ends the open episode: its window is over — the
            // supervisor only reports again once a later outage resolves.
            self.flush_daemon_recovery_report(cx);
            self.daemon_recovery_episode = Some(DaemonRecoveryEpisode {
                key,
                cause: report.cause,
                outcome: report.outcome,
                exit: report.exit,
                replaced: report.replaced,
                sessions_resumed: 0,
                flush_at: Instant::now() + DAEMON_RECOVERY_COUNT_WINDOW,
            });
        }
        changed
    }

    /// Emit the `daemon.recovery` analytics event for the open episode. The
    /// daemon's memory reading is fetched on a background executor: a
    /// restarted daemon reports the last sample the previous process wrote,
    /// a reconnected one reports its current sample, and an unreachable
    /// daemon answers nothing so the fields stay absent.
    fn flush_daemon_recovery_report(&mut self, cx: &mut Context<Self>) {
        let Some(episode) = self.daemon_recovery_episode.take() else {
            return;
        };
        let client = self
            .daemons
            .supervisor(episode.key)
            .map(|supervisor| supervisor.client());
        let analytics = self.analytics.clone();
        cx.background_executor()
            .spawn(async move {
                let (sample, previous_boot_clean) = match (episode.outcome, client) {
                    (waku_client::DaemonRecoveryOutcome::Recovered, Some(client)) => client
                        .request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::GetDaemonStats,
                        )
                        .ok()
                        .and_then(|payload| match payload {
                            waku_client::ResponsePayload::DaemonStats {
                                current,
                                previous_boot,
                                previous_boot_clean,
                            } => Some((
                                match episode.cause {
                                    // A disconnect means the daemon never died —
                                    // its own latest sample is the honest reading.
                                    waku_client::DaemonRecoveryCause::Disconnect => {
                                        current.or(previous_boot)
                                    }
                                    _ => previous_boot.or(current),
                                },
                                Some(previous_boot_clean),
                            )),
                            _ => None,
                        })
                        .unwrap_or_default(),
                    _ => (None, None),
                };
                let cause = match episode.cause {
                    waku_client::DaemonRecoveryCause::UnexpectedExit => "unexpected_exit",
                    waku_client::DaemonRecoveryCause::Disconnect => "disconnect",
                    waku_client::DaemonRecoveryCause::Rebuild => "rebuild",
                };
                let outcome = match episode.outcome {
                    waku_client::DaemonRecoveryOutcome::Recovered => "recovered",
                    waku_client::DaemonRecoveryOutcome::Unreachable => "unreachable",
                };
                let daemon_rss_mb = sample.as_ref().and_then(|sample| sample.daemon_rss_mb);
                let children_rss_mb = sample.and_then(|sample| sample.children_rss_mb);
                let exit_code = episode.exit.and_then(|exit| exit.code);
                let exit_signal = episode.exit.and_then(|exit| exit.signal);
                // The same record lands on disk — PostHog is remote-only, so
                // without the local copy a restart's cause leaves no trace.
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_secs())
                    .unwrap_or_default();
                crate::daemon::log_daemon_recovery(&serde_json::json!({
                    "at": at,
                    "atLocal": crate::diagnostics::local_iso(at),
                    "app": crate::diagnostics::app_build(),
                    "daemon": match episode.key {
                        waku_client::DaemonKey::Local => "local".to_owned(),
                        waku_client::DaemonKey::Remote(id) => id.to_string(),
                    },
                    "cause": cause,
                    "outcome": outcome,
                    "sessionsResumed": episode.sessions_resumed,
                    "daemonRssMb": daemon_rss_mb,
                    "childrenRssMb": children_rss_mb,
                    "exitCode": exit_code,
                    "exitSignal": exit_signal,
                    "previousBootClean": previous_boot_clean,
                    "replaced": episode.replaced,
                }));
                analytics.track(crate::analytics::Event::DaemonRecovery {
                    cause,
                    outcome,
                    sessions_resumed: episode.sessions_resumed,
                    daemon_rss_mb,
                    children_rss_mb,
                    exit_code,
                    exit_signal,
                    previous_boot_clean,
                    replaced: episode.replaced,
                });
            })
            .detach();
    }

    /// The soonest timer the pump must wake for: background log output
    /// batching, a recovery episode reaching the end of its count window,
    /// or an employee sidebar row reaching the end of its avatar wait.
    fn next_timed_pump_delay(&self) -> Option<Duration> {
        [
            self.background_output_refresh_delay(),
            self.sidebar_employee_avatar_wake_delay(),
            self.daemon_recovery_episode
                .as_ref()
                .map(|episode| episode.flush_at.saturating_duration_since(Instant::now())),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// `reviewChanged` broadcasts — an origin's `qa` state moved here or
    /// on a friend's machine. Matching the URL to a project would take a
    /// git call on the UI thread, so refresh the open Review tab; it is
    /// the only surface that reads the queue.
    fn drain_review_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while self.review_events.try_recv().is_ok() {
            changed = true;
        }
        if !changed {
            return false;
        }
        if self.state.review_queue_enabled
            && let Some(project_id) = self.projects_page
            && self
                .projects_page_states
                .get(&project_id)
                .is_some_and(|state| state.tab == crate::app::projects::ProjectsTab::Review)
        {
            self.projects_refresh_review(project_id, cx);
        }
        true
    }

    fn drain_friends_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut latest = None;
        while let Ok(state) = self.friends_events.try_recv() {
            latest = Some(state);
        }
        let Some(state) = latest else {
            return false;
        };
        // The first document is a baseline — without a prior `friend_code`
        // there is nothing to diff against, so its contents count as
        // history, not new activity.
        let have_baseline = !self.friends_state.friend_code.is_empty();
        if have_baseline {
            for friend in &state.friends {
                let known = self
                    .friends_state
                    .friends
                    .iter()
                    .any(|old| old.node_id == friend.node_id);
                if let Some(draft) = &friend.status_draft
                    && !self
                        .friends_state
                        .friends
                        .iter()
                        .any(|f| f.status_draft.as_ref().is_some_and(|d| d.id == draft.id))
                {
                    self.show_toast(tr!("friends.review_status"));
                }
                if !known {
                    self.analytics.track(crate::analytics::Event::FriendAdded);
                }
            }
            for transfer in &state.transfers {
                let was_terminal = self
                    .friends_state
                    .transfers
                    .iter()
                    .find(|old| old.id == transfer.id)
                    .is_some_and(|old| transfer_is_terminal(old.status));
                if transfer_is_terminal(transfer.status) && !was_terminal {
                    self.analytics
                        .track(crate::analytics::Event::TransferFinished {
                            direction: match transfer.direction {
                                waku_client::friends::TransferDirection::Outgoing => "outgoing",
                                waku_client::friends::TransferDirection::Incoming => "incoming",
                            },
                            outcome: match transfer.status {
                                waku_client::friends::TransferStatus::Done => "done",
                                waku_client::friends::TransferStatus::Failed => "failed",
                                waku_client::friends::TransferStatus::Cancelled => "cancelled",
                                _ => unreachable!("checked by transfer_is_terminal"),
                            },
                        });
                }
            }
        }
        // Transfers that gained a session since the last document are fresh
        // receipts — badge them so the bell offers "go to latest".
        for transfer in &state.transfers {
            let had_session = self
                .friends_state
                .transfers
                .iter()
                .any(|old| old.id == transfer.id && old.session_id.is_some());
            if !had_session
                && let Some(session_id) = transfer.session_id
                && !sidebar::sidebar_session_selected(
                    self.state.selected_session,
                    self.pending_session_activation.map(|p| p.session_id),
                    session_id,
                )
            {
                self.unread_sweep_visited.remove(&session_id);
                self.state
                    .unseen_completions
                    .insert(session_id, unix_time());
            }
        }
        // Fresh sync alerts surface as a toast even when Friends isn't
        // open — a stopped rebase blocks sync until someone decides.
        let old_alert_ids: std::collections::HashSet<String> = self
            .friends_state
            .sync_alerts
            .iter()
            .map(|alert| alert.id.clone())
            .collect();
        for alert in &state.sync_alerts {
            if old_alert_ids.contains(alert.id.as_str()) {
                continue;
            }
            match alert.kind {
                waku_client::friends::SyncAlertKind::Conflict => {
                    self.show_toast(tr!(
                        "friends.sync_toast_conflict",
                        branch = alert.branch.clone()
                    ));
                }
                waku_client::friends::SyncAlertKind::RefusedDirtyWorktree => {
                    self.show_toast(tr!(
                        "friends.sync_toast_refused",
                        branch = alert.branch.clone()
                    ));
                }
            }
        }
        // Mirror the display name into its editor — but only while the
        // field still shows the last broadcast value, so typing a new name
        // is never clobbered by an unrelated friends update.
        let previous_name = std::mem::replace(&mut self.friends_state, state).display_name;
        if self.friend_name_input.read(cx).content() == previous_name {
            let name = self.friends_state.display_name.clone();
            self.friend_name_input
                .update(cx, |input, cx| input.set_content(name, cx));
        }
        // Presence is lazy — a fresh document is the cheapest place to
        // refresh probe verdicts for the open page.
        if self.settings_page == Some(SettingsPage::Friends) {
            self.probe_friends(cx);
        }
        self.refresh_open_command_palette(cx);
        cx.notify();
        true
    }

    /// Fold `pairingChanged` broadcasts into the pairing document — pair
    /// requests arriving and the paired-device roster.
    fn drain_pairing_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut latest = None;
        while let Ok(state) = self.pairing_events.try_recv() {
            latest = Some(state);
        }
        let Some(state) = latest else {
            return false;
        };
        self.pairing_state = state;
        cx.notify();
        true
    }

    /// Fold LAN discovery updates into `nearby_daemons` — the browser's
    /// `Found`/`Gone` feed keyed by endpoint id.
    fn drain_discovery_events(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(discovery) = &self.daemon_discovery else {
            return false;
        };
        let mut changed = false;
        while let Ok(update) = discovery.updates.try_recv() {
            match update {
                waku_client::discover::DiscoveryUpdate::Found(daemon) => {
                    // Our own endpoint announces itself on the same
                    // multicast domain — pairing with ourselves is noise.
                    let own = self
                        .friends_state
                        .friend_code
                        .strip_prefix("gfr-")
                        .unwrap_or("");
                    if daemon.endpoint_id.to_string() == own {
                        continue;
                    }
                    self.nearby_daemons
                        .insert(daemon.endpoint_id.to_string(), daemon);
                }
                waku_client::discover::DiscoveryUpdate::Gone(endpoint_id) => {
                    self.nearby_daemons.remove(&endpoint_id.to_string());
                }
            }
            changed = true;
        }
        if changed {
            cx.notify();
        }
        changed
    }

    /// Fold `automationsChanged` broadcasts into the per-daemon mirrors;
    /// the newest document per daemon wins within one drain.
    fn drain_automations_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((key, state)) = self.automations_events.try_recv() {
            // A daemon's first document is a baseline — its history is
            // already terminal, so only transitions after it count.
            if let Some(previous) = self.automations.get(&key) {
                for run in &state.runs {
                    let was_terminal = previous
                        .runs
                        .iter()
                        .find(|old| old.id == run.id)
                        .is_some_and(|old| old.status.is_terminal());
                    if run.status.is_terminal() && !was_terminal {
                        self.analytics.track(crate::analytics::Event::AutomationRunFinished {
                            trigger: match run.trigger {
                                waku_client::automations::AutomationTrigger::Scheduled => {
                                    "scheduled"
                                }
                                waku_client::automations::AutomationTrigger::Manual => "manual",
                                waku_client::automations::AutomationTrigger::Webhook => "webhook",
                            },
                            outcome: match run.status {
                                waku_client::automations::AutomationRunStatus::Completed => {
                                    "completed"
                                }
                                waku_client::automations::AutomationRunStatus::Failed => "failed",
                                waku_client::automations::AutomationRunStatus::SkippedPrecheck => {
                                    "skipped_precheck"
                                }
                                waku_client::automations::AutomationRunStatus::SkippedMissed => {
                                    "skipped_missed"
                                }
                                waku_client::automations::AutomationRunStatus::SkippedUnavailable => {
                                    "skipped_unavailable"
                                }
                                _ => unreachable!("checked by is_terminal"),
                            },
                            duration_seconds: run
                                .started_at
                                .zip(run.finished_at)
                                .map(|(started, finished)| finished.saturating_sub(started)),
                        });
                    }
                }
            }
            self.automations.insert(key, state);
            changed = true;
        }
        if changed {
            cx.notify();
        }
        changed
    }

    /// Fire a lazy presence probe at every known friend. The daemon no-ops
    /// probes that are still fresh, so this is safe to call on every
    /// `friendsChanged` delivery while the page is open.
    pub(super) fn probe_friends(&self, cx: &mut Context<Self>) {
        let client = self.daemon.client();
        let node_ids: Vec<String> = self
            .friends_state
            .friends
            .iter()
            .map(|friend| friend.node_id.clone())
            .collect();
        cx.background_executor()
            .spawn(async move {
                for node_id in node_ids {
                    let _ = client.notify(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::ProbeFriend { node_id },
                    );
                }
            })
            .detach();
    }

    /// Presence is lazy but the open page refreshes it: while Settings →
    /// Friends stays mounted, re-probe every ~60s (the daemon still dedupes
    /// verdicts fresher than 30s). Leaving the page or reopening it retires
    /// the previous loop via the generation counter.
    pub(super) fn start_friends_presence_loop(&mut self, cx: &mut Context<Self>) {
        let generation = self.friends_probe_generation.get().wrapping_add(1);
        self.friends_probe_generation.set(generation);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.friends_probe_generation.get() != generation
                            || this.settings_page != Some(SettingsPage::Friends)
                        {
                            return false;
                        }
                        this.probe_friends(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    /// Send one friends command off the UI thread. State changes arrive through
    /// `friendsChanged`; status requests also show their send outcome.
    pub(super) fn friends_command(
        &mut self,
        command: waku_client::Command,
        cx: &mut Context<Self>,
    ) {
        let requested = matches!(
            &command,
            waku_client::Command::FriendStatus {
                action: waku_client::friends::StatusAction::Request,
                ..
            }
        );
        if requested {
            self.show_progress_toast(tr!("friends.requesting_status"), PROGRESS_TOAST_DURATION);
            cx.notify();
        }
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let error = cx
                .background_executor()
                .spawn(async move { client.request(Uuid::nil(), Uuid::nil(), command) })
                .await
                .err()
                .map(|error| error.to_string());
            if let Some(error) = error {
                let _ = this.update(cx, |this, cx| {
                    this.show_toast(tr!("friends.command_failed", error = error));
                    cx.notify();
                });
            } else if requested {
                let _ = this.update(cx, |this, cx| {
                    this.show_success_toast(tr!("friends.status_requested"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Whether this session is a friend's shared session we're watching —
    /// read-only, so the composer and every mutation path stay hidden.
    pub(super) fn is_friend_session(&self, session_id: Uuid) -> bool {
        self.friend_sessions.contains_key(&session_id)
    }

    /// Fetch a shared project's session list for the friends panel;
    /// results land in `friend_session_lists`.
    pub(super) fn fetch_friend_sessions(
        &mut self,
        node_id: String,
        origin_url: String,
        cx: &mut Context<Self>,
    ) {
        let key = friends::friend_session_list_key(&node_id, &origin_url);
        self.friend_session_lists
            .insert(key.clone(), friends::FriendSessionList::Loading);
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::GetFriendSessions {
                            node_id,
                            origin_url,
                        },
                    )
                })
                .await;
            let list = match result {
                Ok(waku_client::ResponsePayload::FriendSessions { sessions }) => {
                    friends::FriendSessionList::Ready(sessions)
                }
                Ok(_) => friends::FriendSessionList::Error(
                    "the daemon returned an invalid response".into(),
                ),
                Err(error) => friends::FriendSessionList::Error(error.to_string()),
            };
            let _ = this.update(cx, move |this, cx| {
                this.friend_session_lists.insert(key, list);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Open a friend's shared session as a live, read-only view. The
    /// snapshot seeds the transcript; the watch runtime then applies the
    /// friend's events as they arrive.
    pub(super) fn open_friend_session(
        &mut self,
        node_id: String,
        origin_url: String,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.is_friend_session(session_id) {
            self.select_session(session_id, cx);
            return;
        }
        let peer_name = self
            .friends_state
            .friends
            .iter()
            .find(|friend| friend.node_id == node_id)
            .map(|friend| {
                friend
                    .nickname
                    .clone()
                    .unwrap_or_else(|| friend.name.clone())
            })
            .unwrap_or_else(|| tr!("friends.a_friend").to_string());
        let client = self.daemon.client();
        let request_peer = node_id.clone();
        let request_origin = origin_url.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::WatchFriendSession {
                            node_id: request_peer,
                            origin_url: request_origin,
                            session_id,
                        },
                    )
                })
                .await;
            let _ = this.update(cx, move |waku, cx| {
                match result {
                    Ok(waku_client::ResponsePayload::FriendSession { session }) => {
                        waku.install_friend_watch(*session, peer_name, cx);
                        waku.select_session(session_id, cx);
                    }
                    Ok(_) => waku.show_toast(tr!(
                        "friends.command_failed",
                        error = "the daemon returned an invalid response"
                    )),
                    Err(error) => {
                        waku.show_toast(tr!("friends.command_failed", error = error.to_string()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_friend_watch(
        &mut self,
        mut session: AgentSession,
        peer_name: String,
        cx: &mut Context<Self>,
    ) {
        let session_id = session.id;
        let (event_tx, events) = driver::event_channel(self.event_wake_tx.clone());
        let handle = match driver::watch_friend_session(
            self.daemon.client(),
            session_id,
            peer_name.clone(),
            event_tx,
        ) {
            Ok(handle) => handle,
            Err(error) => {
                self.show_toast(tr!("friends.command_failed", error = error.to_string()));
                return;
            }
        };
        // The snapshot is the whole session — no hydration pass needed.
        session.detail_loaded = true;
        if let Some(existing) = self
            .state
            .sessions
            .iter_mut()
            .find(|existing| existing.id == session_id)
        {
            *existing = session;
        } else {
            self.state.sessions.push(session);
        }
        self.friend_sessions.insert(
            session_id,
            friends::FriendWatch {
                peer_name,
                closed: None,
            },
        );
        self.runtimes.insert(
            session_id,
            SessionRuntime {
                driver: handle,
                options_generation: Uuid::nil(),
                options_in_flight: None,
                options_deferred: false,
                events,
                pending_events: VecDeque::new(),
                pending_steers: VecDeque::new(),
                stream_phase: None,
                detail_visible: None,
                pending_reasoning_newlines: 0,
                stream_remeasure_pending: false,
                pending_permission: None,
                pending_daemon_request: None,
                pending_user_input: None,
                pending_computer_approval: None,
                computer_use_previews: Vec::new(),
                computer_session_grants: HashSet::new(),
                last_driver_error: None,
                last_active_at: Instant::now(),
                last_background_refresh_at: Instant::now()
                    .checked_sub(BACKGROUND_WORK_REFRESH_INTERVAL)
                    .unwrap_or_else(Instant::now),
                sandbox_setup: None,
            },
        );
        // The watch just hydrated a transcript; the runtime pin above keeps
        // this one while older rows outside the window can go.
        self.trim_resident_transcripts();
        signal_event_pump(&self.event_wake_tx);
        cx.notify();
    }

    /// Detach the watch and drop the session row — the friend's session
    /// stays untouched; we just stop looking at it.
    pub(super) fn stop_watching_friend_session(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.friend_sessions.remove(&session_id).is_none() {
            return;
        }
        if let Some(runtime) = self.runtimes.remove(&session_id) {
            runtime.driver.close();
        }
        self.state
            .sessions
            .retain(|session| session.id != session_id);
        self.transcript_scroll_positions.remove(&session_id);
        self.background_work.remove(&session_id);
        self.right_panel_states
            .remove(&RightPanelOwner::Session(session_id));
        // A watched chat's scratchpad goes with it — this also pauses the
        // mic when the removed session held the tap.
        self.sync_voice_scratchpad_capture(cx);
        if self.state.selected_session == Some(session_id) {
            self.state.selected_session = None;
            self.sync_voice_scratchpad_capture(cx);
            // The dead session's strip transfers to Bare rather than
            // parking under a key nothing selects again.
            if self.right_panel_live_owner == RightPanelOwner::Session(session_id) {
                self.right_panel_live_owner = RightPanelOwner::Bare;
            }
            self.sync_right_panel_owner(cx);
        }
        self.save();
        cx.notify();
    }

    /// A watched friend session's stream ended — `true` the friend
    /// revoked sharing, `false` the connection dropped.
    fn drain_friend_session_closed_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((session_id, revoked)) = self.friend_session_closed_events.try_recv() {
            if let Some(watch) = self.friend_sessions.get_mut(&session_id) {
                watch.closed = Some(revoked);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
        changed
    }

    /// The watch state for the selected session, when it's a friend's.
    pub(super) fn selected_friend_watch(&self) -> Option<&friends::FriendWatch> {
        self.state
            .selected_session
            .and_then(|session_id| self.friend_sessions.get(&session_id))
    }

    /// Fold a `settingsChanged` broadcast into the local mirrors. The
    /// supervisor's cache is marked persisted so the writer thread does not
    /// echo the document back; the palette and settings pages read the new
    /// command list on the next frame. A command an agent added is the one
    /// settings write the user did not see happen, so it gets a toast.
    fn apply_remote_daemon_settings(
        &mut self,
        key: waku_client::DaemonKey,
        settings: waku_client::DaemonSettings,
        cx: &mut Context<Self>,
    ) {
        // Remote hosts keep their own mirror — provider binary overrides and
        // custom commands are host-local — while `state` stays the merged
        // copy of the local daemon's document.
        if let waku_client::DaemonKey::Remote(host) = key {
            if let Some(supervisor) = self.daemons.supervisor(key) {
                supervisor.note_remote_settings(settings.clone());
            }
            // A host that just enabled its own Boss experiment has a
            // document this client may never have pulled — fetch it rather
            // than waiting for the next task-state revision.
            if settings.boss_experiment_enabled && !self.boss_ui.states.contains_key(&key) {
                self.refresh_boss_state_on(key, cx);
            }
            self.remote_daemon_settings.insert(host, settings);
            // The host's own provider_binary_overrides just became known (or
            // changed): re-detect so its probes reflect them.
            self.refresh_provider_detection_on(key, None);
            cx.notify();
            return;
        }
        let known: HashSet<Uuid> = self
            .state
            .custom_commands
            .iter()
            .map(|command| command.id)
            .collect();
        let agent_added: Vec<String> = settings
            .custom_commands
            .iter()
            .filter(|command| command.created_by_task.is_some() && !known.contains(&command.id))
            .map(|command| command.display_name().to_owned())
            .collect();
        self.daemon.note_remote_settings(settings.clone());
        self.state.apply_daemon_settings(settings);
        if self.state.sync_auto_favorite() {
            if let Err(error) = self.store.save_app_settings(&self.state) {
                eprintln!("could not save Auto favorite state: {error}");
            }
        }
        if self.state.boss_experiment_enabled {
            // The settings write only queued with the daemon — this
            // broadcast is the first moment its Boss document is fetchable.
            // Clients that connected while the experiment was off hold no
            // state for the host and must pull it now.
            if !self.boss_ui.states.contains_key(&key) {
                self.refresh_boss_state_on(key, cx);
            }
        } else {
            self.boss_ui.page = None;
            self.boss_ui.command_deliverable = None;
            self.boss_ui.pending_deliverable = None;
            self.unmount_deliverable_page(cx);
        }
        // Inference-provider config rides the same document — the first
        // settings broadcast is the earliest the editor can seed from.
        self.seed_inference_inputs(cx);
        if let Some(name) = agent_added.first() {
            self.show_toast(tr!("commands.agent_added", name = name));
        }
        cx.notify();
    }

    fn apply_remote_task_state(
        &mut self,
        key: waku_client::DaemonKey,
        mut snapshot: RemoteTaskStateSnapshot,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(qa) = &self.qa_window {
            snapshot
                .sessions
                .retain(|session| session.id == qa.record.session_id);
        }
        // Dropping boss-managed rows here also retires rows merged while
        // the flag was on and keeps them out of the cached catalog. The
        // local daemon's rows stay: toggling the flag there must not strand
        // in-flight employee work already tracked in this client.
        if key.is_remote() {
            let boss_experiment_enabled = self.state.boss_experiment_enabled;
            snapshot
                .sessions
                .retain(|session| remote_session_visible(session, boss_experiment_enabled));
        }
        snapshot
            .sessions
            .retain(|session| !self.sidebar_intents.task_removed(session.id));
        self.sidebar_intents.wake();
        let intent_cleanups = self.sidebar_intents.cleanup_ids();
        self.pending_workspace_cleanups.extend(
            snapshot
                .sessions
                .iter()
                .filter(|session| {
                    session.archived_at.is_some() && intent_cleanups.contains(&session.id)
                })
                .map(|session| session.id),
        );
        let runtime_ids = self.runtimes.keys().copied().collect::<HashSet<_>>();
        for session in &mut snapshot.sessions {
            self.pending_task_metadata.observe_raw(session);
            self.sidebar_intents.observe_task(session);
            self.pending_task_metadata.overlay(session);
        }
        for session in &snapshot.sessions {
            if session.archived_at.is_some() {
                self.detach_pinned_session_terminals(session.id, cx);
            }
        }
        let known_session_ids = self
            .state
            .sessions
            .iter()
            .map(|session| session.id)
            .collect::<HashSet<_>>();
        let remote_ids = snapshot
            .sessions
            .iter()
            .map(|session| session.id)
            .collect::<HashSet<_>>();
        let completion_reads: HashMap<_, _> = snapshot
            .sessions
            .iter()
            .filter_map(|session| {
                let completion = session.task_completion?;
                Some((
                    session.id,
                    (completion.turn_id, session.seen_task_completion),
                ))
            })
            .collect();
        // Only this daemon's rows may be removed or replaced — the merged
        // list also carries every other host's sessions and projects.
        let removed = merge_remote_session_catalog(
            &mut self.state.sessions,
            snapshot.sessions.clone(),
            // Watched friend sessions are borrowed from a peer — no
            // daemon's catalog owns or retires them.
            |session_id| {
                self.daemons.session_owner(session_id) == key
                    && !self.friend_sessions.contains_key(&session_id)
            },
            |session_id| runtime_ids.contains(&session_id),
            fresh,
            &self.submission_preparations,
        );
        // Incognito rows the restarted daemon forgot ride the next save back:
        // SaveTaskState adopts a detail-loaded started session it does not
        // know, `provider_cursor` included, so an idle one simply reappears
        // and a busy one's attach misses fall into `resume_lost_runtime`.
        if fresh {
            let reregister: Vec<Uuid> = self
                .state
                .sessions
                .iter()
                .filter(|session| {
                    session.incognito
                        && session.detail_loaded
                        && session.has_started()
                        && !remote_ids.contains(&session.id)
                        && self.daemons.session_owner(session.id) == key
                })
                .map(|session| session.id)
                .collect();
            for session_id in &reregister {
                self.state.mark_session_dirty(*session_id);
            }
            if !reregister.is_empty() {
                self.save();
            }
        }
        for session_id in &removed {
            self.pending_task_metadata.remove(session_id);
            self.runtime_attach_pending.remove(session_id);
            self.pending_session_cancels.remove(session_id);
            self.runtime_attach_misses.remove(session_id);
            self.pending_runtime_resumes.remove(session_id);
            self.runtimes.remove(session_id);
            self.background_work.remove(session_id);
            self.remove_right_panel_session_state(*session_id, cx);
            self.remove_side_chat_surface(*session_id, cx);
            self.side_chat_views.remove(session_id);
            self.side_chat_composers.remove(session_id);
            self.task_switcher.remove(*session_id);
            self.project_switcher.session_removed(*session_id);
            self.transcript_scroll_positions.remove(session_id);
        }
        merge_remote_project_catalog(
            &mut self.state.projects,
            snapshot.projects.clone(),
            |project_id| self.daemons.project_owner(project_id) == key,
        );
        Project::resolve_display_names(&mut self.state.projects);
        // Sessions the merge just learned about were made outside this UI —
        // an automation run, the CLI, or another client on this daemon.
        for session in &self.state.sessions {
            if !known_session_ids.contains(&session.id) {
                self.track_task_created(session, "external");
            }
        }
        if let waku_client::DaemonKey::Remote(host) = key {
            self.daemons.replace_remote_catalog(
                host,
                &snapshot
                    .projects
                    .iter()
                    .map(|project| project.id)
                    .collect::<Vec<_>>(),
                &remote_catalog_session_ids(
                    &snapshot.projects,
                    &snapshot.sessions,
                    &self.state.sessions,
                ),
            );
            for project in self.boss_ui.projects.values() {
                if self
                    .boss_ui
                    .states
                    .get(&key)
                    .is_some_and(|state| state.identity.id == project.id)
                {
                    self.daemons.claim_project(project.id, key);
                }
            }
            self.remote_catalogs.insert(host, snapshot);
            self.save_remote_catalogs();
        }
        self.sync_boss_git_panel(cx);

        let mut dots_changed = false;
        for session in &mut self.state.sessions {
            let Some(&(turn_id, seen)) = completion_reads.get(&session.id) else {
                continue;
            };
            let Some(completion) = session
                .task_completion
                .filter(|completion| completion.turn_id == turn_id)
            else {
                continue;
            };
            if session.boss_managed
                || session.incognito
                || self.friend_sessions.contains_key(&session.id)
            {
                continue;
            }
            session.seen_task_completion = seen;
            let pending = self
                .state
                .pending_task_completion_reads
                .get(&session.id)
                .filter(|change| change.turn_id == completion.turn_id);
            let read = pending.map_or(
                session.seen_task_completion == Some(completion.turn_id),
                |change| change.read,
            );
            if read {
                dots_changed |= self.state.unseen_completions.remove(&session.id).is_some();
            } else {
                let stamp = self.state.unseen_completions.entry(session.id).or_default();
                if *stamp < completion.at {
                    *stamp = completion.at;
                    self.unread_sweep_visited.remove(&session.id);
                    dots_changed = true;
                }
            }
        }
        for id in &removed {
            dots_changed |= self
                .state
                .pending_task_completion_reads
                .remove(id)
                .is_some();
            dots_changed |= self.state.unseen_completions.remove(id).is_some();
        }
        let pending: Vec<_> = self
            .state
            .pending_task_completion_reads
            .keys()
            .copied()
            .filter(|id| self.daemons.session_owner(*id) == key && remote_ids.contains(id))
            .collect();
        for id in pending {
            self.send_task_completion_read(id, cx);
        }
        if dots_changed {
            if let Err(error) = self.store.defer_app_state(&self.state) {
                eprintln!("could not save unread task dots: {error}");
            }
            cx.notify();
        }

        let attach = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                session.status.is_busy()
                    || (self.state.selected_session == Some(session.id) && session.has_started())
            })
            .map(|session| session.id)
            .collect::<Vec<_>>();
        for session_id in attach {
            self.start_runtime_attachment(session_id, cx);
        }

        if self.state.selected_session.is_some_and(|selected| {
            !self
                .state
                .sessions
                .iter()
                .any(|session| session.id == selected)
        }) {
            let previous_project = self.state.selected_project;
            self.state.selected_session = None;
            self.sync_voice_scratchpad_capture(cx);
            let next = self
                .state
                .sessions
                .iter()
                .filter(|session| {
                    previous_project.is_none_or(|project| session.project_id == project)
                })
                .max_by_key(|session| session.updated_at)
                .map(|session| session.id)
                .or_else(|| {
                    self.state
                        .sessions
                        .iter()
                        .max_by_key(|session| session.updated_at)
                        .map(|session| session.id)
                });
            if let Some(next) = next {
                self.select_session(next, cx);
            } else if let Some(project_id) = self
                .state
                .selected_project
                .filter(|project_id| {
                    self.state
                        .projects
                        .iter()
                        .any(|project| project.id == *project_id)
                })
                .or_else(|| self.state.projects.first().map(|project| project.id))
            {
                self.state.selected_project = Some(project_id);
                self.create_session_for(project_id, self.state.last_provider, cx);
            }
            // Covers the no-selection landing too — select/create swap
            // through their own activation, this is a no-op then.
            self.sync_right_panel_owner(cx);
        }
    }

    pub(super) fn start_runtime_attachment(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            && session.uses_antigravity_terminal()
        {
            // Legacy Antigravity tasks own an app-local terminal.
            if self.pending_session_cancels.remove(&session_id) {
                self.cancel_session_turn(session_id, cx);
                return;
            }
            if self.state.selected_session == Some(session_id) {
                self.ensure_agy_terminal(session_id, cx);
            }
            return;
        }
        if (self.task_detail_visible(session_id)
            || self.pending_session_cancels.contains(&session_id))
            && self.state.sessions.iter().any(|session| {
                session.id == session_id && !session.detail_loaded && !session.incognito
            })
        {
            self.ensure_session_loaded(session_id, cx);
            return;
        }
        if self.runtimes.contains_key(&session_id)
            // A submission already starting this session installs its own
            // runtime; an attach racing it would subscribe a second handle
            // to the same daemon runtime.
            || self.submission_preparations.contains(&session_id)
            || self.runtime_submission_checks.contains_key(&session_id)
            || self.runtime_attach_pending.contains(&session_id)
        {
            return;
        }
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            // The owning remote host has not connected yet. Reaching for the
            // session is use, so start its interactive connect; its first
            // catalog snapshot re-enters here for every busy session it
            // reports.
            if let waku_client::DaemonKey::Remote(host) = self.daemons.session_owner(session_id) {
                self.use_remote_host(host, cx);
            }
            return;
        };
        self.runtime_attach_pending.insert(session_id);
        let event_wake = self.event_wake_tx.clone();
        let (replay_cursor, hydrate) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| {
                (
                    session.runtime_event_cursor,
                    // An incognito row owns no stored detail to fetch — its
                    // transcript lives in this process only.
                    !session.detail_loaded
                        && !session.incognito
                        && self.task_detail_visible(session_id),
                )
            })
            .unwrap_or((None, false));
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    attach_driver(daemon, session_id, replay_cursor, hydrate, event_wake)
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_runtime_attachment(session_id, result, cx);
            });
        })
        .detach();
    }

    /// The supervisor that owns a session — `None` when its remote host is
    /// configured but not connected, or the record was removed.
    pub(super) fn daemon_for_session(
        &self,
        session_id: Uuid,
    ) -> Option<waku_client::DaemonSupervisor> {
        self.daemons.daemon_for_session(session_id)
    }

    pub(super) fn daemon_for_project(
        &self,
        project_id: Uuid,
    ) -> Option<waku_client::DaemonSupervisor> {
        self.daemons.daemon_for_project(project_id)
    }

    /// Resolve a filesystem path to the daemon that owns it: the project — or
    /// session worktree — containing it. Local projects win over remote ones
    /// on an identical path string; a path no catalog row owns is local. The
    /// key is returned even when its remote supervisor is not connected, so
    /// callers can distinguish "offline remote" from "local".
    pub(super) fn daemon_key_for_path(&self, path: &std::path::Path) -> waku_client::DaemonKey {
        let mut remote_match = None;
        let mut remote_len = 0;
        for project in self
            .state
            .projects
            .iter()
            .chain(self.boss_ui.projects.values())
        {
            if path == project.path || path.starts_with(&project.path) {
                match self.daemons.project_owner(project.id) {
                    waku_client::DaemonKey::Local => return waku_client::DaemonKey::Local,
                    waku_client::DaemonKey::Remote(host) => {
                        if project.path.as_os_str().len() > remote_len {
                            remote_len = project.path.as_os_str().len();
                            remote_match = Some(host);
                        }
                    }
                }
            }
        }
        for session in &self.state.sessions {
            let Some(workspace) = session.workspace.path() else {
                continue;
            };
            if path == workspace || path.starts_with(workspace) {
                match self.daemons.session_owner(session.id) {
                    waku_client::DaemonKey::Local => return waku_client::DaemonKey::Local,
                    waku_client::DaemonKey::Remote(host) => {
                        if workspace.as_os_str().len() > remote_len {
                            remote_len = workspace.as_os_str().len();
                            remote_match = Some(host);
                        }
                    }
                }
            }
        }
        remote_match
            .map(waku_client::DaemonKey::Remote)
            .unwrap_or(waku_client::DaemonKey::Local)
    }

    /// The supervisor for `path`'s owner, falling back to the local daemon
    /// only when the owner is local. A disconnected remote resolves to its
    /// missing supervisor, not to the wrong machine.
    pub(super) fn daemon_for_path(
        &self,
        path: &std::path::Path,
    ) -> Option<waku_client::DaemonSupervisor> {
        self.daemons.supervisor(self.daemon_key_for_path(path))
    }

    /// Whether `path` lives on a remote host's filesystem — gates every
    /// local-OS affordance (reveal, open-in-app, desktop terminal).
    pub(super) fn is_remote_path(&self, path: &std::path::Path) -> bool {
        self.daemon.is_remote()
            || matches!(
                self.daemon_key_for_path(path),
                waku_client::DaemonKey::Remote(_)
            )
    }

    pub(super) fn workspace_client_for_project(
        &self,
        project_id: Uuid,
    ) -> Option<waku_client::WorkspaceClient> {
        self.daemon_for_project(project_id)
            .map(|daemon| waku_client::WorkspaceClient::new(daemon.client()))
    }

    pub(super) fn workspace_client_for_session(
        &self,
        session_id: Uuid,
    ) -> Option<waku_client::WorkspaceClient> {
        self.daemon_for_session(session_id)
            .map(|daemon| waku_client::WorkspaceClient::new(daemon.client()))
    }

    /// `None` when the path's remote owner is offline — never the local
    /// daemon, which would run the request against a different filesystem.
    pub(super) fn workspace_client_for_path(
        &self,
        path: &std::path::Path,
    ) -> Option<waku_client::WorkspaceClient> {
        self.daemon_for_path(path)
            .map(|daemon| waku_client::WorkspaceClient::new(daemon.client()))
    }

    /// The daemon that should store and serve a composer draft target — the
    /// session's owner for `Session`, the prospective project's owner for
    /// `NewSession`, the local daemon for `Deliverable` since preview pages
    /// mount only there.
    pub(super) fn daemon_for_draft_key(
        &self,
        key: crate::persistence::ComposerDraftKey,
    ) -> Option<waku_client::DaemonSupervisor> {
        match key {
            crate::persistence::ComposerDraftKey::Session(session_id) => {
                self.daemon_for_session(session_id)
            }
            crate::persistence::ComposerDraftKey::NewSession(project_id) => {
                self.daemon_for_project(project_id)
            }
            crate::persistence::ComposerDraftKey::Deliverable(_) => Some(self.daemons.local()),
        }
    }

    /// Whether a catalog row lives on another host — true when the row's
    /// owner is a remote host, or when the app itself is bound to a remote
    /// primary daemon (the env-var connection mode, where every row is).
    pub(super) fn is_remote_session(&self, session_id: Uuid) -> bool {
        self.daemon.is_remote() || self.daemons.is_remote_session(session_id)
    }

    pub(super) fn is_remote_project(&self, project_id: Uuid) -> bool {
        self.daemon.is_remote() || self.daemons.is_remote_project(project_id)
    }

    /// Daemon settings effective for a session's host: the remote mirror when
    /// the session belongs to a remote daemon, the merged local document
    /// otherwise.
    pub(super) fn daemon_settings_for_session(
        &self,
        session_id: Uuid,
    ) -> waku_client::DaemonSettings {
        self.daemon_settings_for_key(self.daemons.session_owner(session_id))
    }

    /// Daemon settings effective for a host: the remote mirror when it has
    /// reported (the local document stands in until then), the merged local
    /// document for the primary daemon.
    pub(super) fn daemon_settings_for_key(
        &self,
        key: waku_client::DaemonKey,
    ) -> waku_client::DaemonSettings {
        match key {
            waku_client::DaemonKey::Remote(host) => self
                .remote_daemon_settings
                .get(&host)
                .cloned()
                .unwrap_or_else(|| self.daemon.settings()),
            waku_client::DaemonKey::Local => self.state.daemon_settings(),
        }
    }

    /// The disable list a host's provider picks respect — the remote daemon's
    /// own settings once mirrored, the local list until then.
    pub(super) fn disabled_providers_on(&self, key: waku_client::DaemonKey) -> &[ProviderKind] {
        match key {
            waku_client::DaemonKey::Remote(host) => self
                .remote_daemon_settings
                .get(&host)
                .map(|settings| settings.disabled_providers.as_slice())
                .unwrap_or(&self.state.disabled_providers),
            waku_client::DaemonKey::Local => &self.state.disabled_providers,
        }
    }

    /// The daemon the model picker's reads and writes describe — the target
    /// session's owner, or the local daemon for the session-less automation
    /// editor.
    pub(super) fn model_picker_daemon_key(&self) -> waku_client::DaemonKey {
        self.model_picker_session()
            .map(|session| self.daemons.session_owner(session.id))
            .unwrap_or(waku_client::DaemonKey::Local)
    }

    /// The daemon the composer's session runs on — its owner, or the local
    /// daemon while no session is bound yet.
    pub(super) fn composer_daemon_key(&self) -> waku_client::DaemonKey {
        self.composer_session()
            .map(|session| self.daemons.session_owner(session.id))
            .unwrap_or(waku_client::DaemonKey::Local)
    }

    /// Persist the per-host catalog cache off the UI thread.
    pub(super) fn save_remote_catalogs(&self) {
        // Incognito projections exist only to keep a live client connected —
        // they never touch the catalog cache on disk.
        let mut catalogs = self.remote_catalogs.clone();
        for catalog in catalogs.values_mut() {
            catalog.sessions.retain(|session| !session.incognito);
        }
        let path = self.remote_catalogs_path.clone();
        std::thread::Builder::new()
            .name("waku-remote-catalogs".into())
            .spawn(move || {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let Ok(bytes) = serde_json::to_vec_pretty(&catalogs) else {
                    return;
                };
                let _ = std::fs::write(path, bytes);
            })
            .ok();
    }

    /// Connect every saved remote host. Each gets its own retry loop so one
    /// dead host never delays the others; a host whose record was removed
    /// stops being retried.
    pub(super) fn connect_remote_hosts(&mut self, cx: &mut Context<Self>) {
        for host in self.state.remote_hosts.clone() {
            self.connect_remote_host(host, cx);
        }
    }

    /// The saved record still points at what this loop tried — an edited or
    /// removed record makes an in-flight loop stale, and its attempts must
    /// not install a supervisor for coordinates the user replaced.
    fn remote_host_record_matches(&self, host: &waku_client::persistence::RemoteHost) -> bool {
        self.state.remote_hosts.iter().any(|record| {
            record.id == host.id
                && record.address == host.address
                && record.token == host.token
                && record.ssh_destination == host.ssh_destination
        })
    }

    fn connect_remote_host(
        &mut self,
        host: waku_client::persistence::RemoteHost,
        cx: &mut Context<Self>,
    ) {
        let host_id = host.id;
        #[cfg(unix)]
        if host.ssh_destination.is_some() {
            self.ensure_askpass_responder(cx);
        }
        // A use trigger on this channel interrupts the backoff for one
        // interactive attempt — the only path that may raise an ssh prompt.
        let (trigger_tx, trigger_rx) = smol::channel::unbounded::<()>();
        self.remote_connect_triggers.insert(host_id, trigger_tx);
        let interactive_permit = self.ssh_interactive_permit.clone();
        cx.spawn(async move |waku, cx| {
            let mut failures = 0_u32;
            let mut first = true;
            loop {
                // The first attempt is immediate; later ones wait out the
                // backoff. Both are background work and run in batch mode —
                // only a trigger upgrades an attempt to interactive.
                let interactive = if first {
                    first = false;
                    false
                } else {
                    futures::select_biased! {
                        request = futures::FutureExt::fuse(trigger_rx.recv()) => match request {
                            Ok(()) => {
                                let _ = waku.update(cx, |waku, _| {
                                    waku.interactive_connects_pending.remove(&host_id);
                                });
                                trigger_is_interactive(&host)
                            }
                            Err(_) => return,
                        },
                        _ = futures::FutureExt::fuse(
                            cx.background_executor().timer(remote_retry_delay(failures)),
                        ) => false,
                    }
                };
                let attempt = if interactive {
                    // Serialized so at most one attempt across all hosts can
                    // raise an askpass prompt — which is also what binds a
                    // request to this host.
                    let _permit = interactive_permit.lock().await;
                    let current = waku
                        .update(cx, |waku, _| {
                            if waku.remote_host_record_matches(&host) {
                                waku.ssh_active_interactive = Some(host_id);
                                waku.ssh_prompt_cancelled = false;
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !current {
                        continue;
                    }
                    let result = cx
                        .background_executor()
                        .spawn({
                            let host = host.clone();
                            async move { connect_remote_supervisor(&host, true) }
                        })
                        .await;
                    let _ = waku.update(cx, |waku, cx| {
                        waku.ssh_active_interactive = None;
                        #[cfg(unix)]
                        waku.drain_ssh_prompts(cx);
                    });
                    result
                } else {
                    cx.background_executor()
                        .spawn({
                            let host = host.clone();
                            async move { connect_remote_supervisor(&host, false) }
                        })
                        .await
                };
                // Triggers queued during an interactive attempt are
                // duplicates of the one just run — honoring them would
                // stack modals. Queued triggers survive a batch attempt:
                // they are intent the attempt could not answer.
                if interactive {
                    while trigger_rx.try_recv().is_ok() {}
                    let _ = waku.update(cx, |waku, _| {
                        waku.interactive_connects_pending.remove(&host_id);
                    });
                }
                match attempt {
                    Ok(outcome) => {
                        let _ = waku.update(cx, |waku, cx| {
                            if waku.remote_host_record_matches(&host) {
                                waku.install_remote_daemon(host_id, outcome, cx);
                            }
                        });
                        return;
                    }
                    Err(error) => {
                        let keep_trying = waku
                            .update(cx, |waku, cx| {
                                let current = waku.remote_host_record_matches(&host);
                                if current {
                                    waku.remote_errors.insert(host_id, error.to_string());
                                    if interactive {
                                        waku.fail_interactive_remote_connect(host_id, &error, cx);
                                    }
                                    cx.notify();
                                }
                                current
                            })
                            .unwrap_or(false);
                        if !keep_trying {
                            return;
                        }
                        failures = failures.saturating_add(1);
                    }
                }
            }
        })
        .detach();
    }

    /// A user action reached for a remote host — selecting or opening one of
    /// its sessions or projects, submitting to it, forking it, or an
    /// explicit retry. Connects it now; for ssh hosts the attempt may raise
    /// the auth prompt, which is exactly what "in use" means.
    pub(super) fn use_remote_host(&mut self, host: Uuid, cx: &mut Context<Self>) {
        #[cfg(unix)]
        if self.ssh_transports.contains_key(&host) {
            // A dead master under a live supervisor is the watcher's repair
            // — the request upgrades its next attempt to interactive.
            if !self.remote_host_connected(host) {
                self.ssh_repair_requests.insert(host);
                cx.notify();
            }
            return;
        }
        if self.remote_host_connected(host) {
            return;
        }
        if self.interactive_connects_pending.insert(host)
            && let Some(trigger) = self.remote_connect_triggers.get(&host)
        {
            let _ = trigger.try_send(());
        }
        cx.notify();
    }

    /// Pending submissions and selected or working sessions keep the host's
    /// transport eligible for repair.
    #[cfg(unix)]
    fn remote_host_in_use(&self, host: Uuid) -> bool {
        self.pending_remote_submissions
            .get(&host)
            .is_some_and(|pending| !pending.is_empty())
            || self.state.sessions.iter().any(|session| {
                self.daemons.session_owner(session.id) == waku_client::DaemonKey::Remote(host)
                    && (self.state.selected_session == Some(session.id) || session.status.is_busy())
            })
    }

    /// A remote supervisor answered: register it so routing, task-state sync,
    /// and draft storage see it, and pull that host's composer drafts into the
    /// merged map without touching keys another daemon owns.
    fn install_remote_daemon(
        &mut self,
        host: Uuid,
        link: RemoteDaemonLink,
        cx: &mut Context<Self>,
    ) {
        self.analytics
            .track(crate::analytics::Event::RemoteConnectFinished {
                transport: self.remote_host_transport(host),
                outcome: "connected",
            });
        #[cfg(unix)]
        if let Some(ssh) = link.ssh {
            self.ssh_transports.insert(host, ssh);
            self.watch_ssh_transport(host, cx);
        }
        let supervisor = link.supervisor;
        self.daemons.add_remote(host, supervisor.clone());
        self.remote_hosts_seen_online.insert(host);
        // Optimistic until the host answers: every provider stays selectable
        // with its fallback catalog so a session can start before (or
        // despite) detection, and only a completed probe may close one.
        let remote_key = waku_client::DaemonKey::Remote(host);
        self.probes.entry(remote_key).or_insert_with(|| {
            ProviderKind::ALL
                .iter()
                .map(|provider| ProviderProbe {
                    provider: *provider,
                    installed: true,
                    path: None,
                    models: crate::model_catalog::fallback_models(*provider),
                    agent_presets: crate::model_catalog::fallback_agent_presets(*provider),
                })
                .collect()
        });
        // The host's provider catalog is its own: sessions routed to it pick
        // from what this detection reports, not the local machine's install.
        self.refresh_provider_detection_on(remote_key, None);
        self.remote_errors.remove(&host);
        self.needs_auth_hosts.remove(&host);
        self.interactive_connects_pending.remove(&host);
        self.remote_connect_triggers.remove(&host);
        #[cfg(unix)]
        self.ssh_repair_requests.remove(&host);
        self.start_task_state_sync(waku_client::DaemonKey::Remote(host), supervisor);
        let drafts = self.composer_draft_store.clone();
        let daemons = self.daemons.clone();
        cx.spawn(async move |waku, cx| {
            let merged = cx
                .background_executor()
                .spawn(async move { drafts.load() })
                .await;
            let _ = waku.update(cx, |waku, _| {
                if let Ok(loaded) = merged {
                    let owns = |id: &Uuid, session: bool| {
                        let owner = if session {
                            daemons.session_owner(*id)
                        } else {
                            daemons.project_owner(*id)
                        };
                        owner == waku_client::DaemonKey::Remote(host)
                    };
                    waku.composer_drafts
                        .sessions
                        .extend(loaded.sessions.into_iter().filter(|(id, _)| owns(id, true)));
                    waku.composer_drafts.new_sessions.extend(
                        loaded
                            .new_sessions
                            .into_iter()
                            .filter(|(id, _)| owns(id, false)),
                    );
                    // Deliverable drafts stay out of a remote merge: preview
                    // pages mount only for the local daemon, so any
                    // deliverable rows a remote holds are not this host's.
                }
            });
        })
        .detach();
        self.resume_pending_remote_submissions(host, cx);
        cx.notify();
    }

    fn resume_pending_remote_submissions(&mut self, host: Uuid, cx: &mut Context<Self>) {
        // Status notifications can lag another disconnect. Leave submissions
        // held until the supervisor's current connection is actually usable.
        if !self.remote_host_connected(host) {
            return;
        }
        for (session_id, submission) in self
            .pending_remote_submissions
            .remove(&host)
            .unwrap_or_default()
        {
            self.submit_submission_for_session(session_id, submission, cx);
        }
    }

    fn checkpoint_remote_submission(
        &mut self,
        session_id: Uuid,
        submission: &mut ComposerSubmission,
    ) -> Result<(), (std::io::Error, crate::persistence::SavedDraft)> {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return Ok(());
        };
        // Incognito and internal prompts retain their in-memory lifetime.
        if session.incognito || submission.hidden || submission.from_durable_queue {
            return Ok(());
        }
        let id = submission.queued_id.unwrap_or_else(Uuid::new_v4);
        if self
            .state
            .remote_submission_drafts
            .iter()
            .any(|draft| draft.id == id)
        {
            return Ok(());
        }
        let recovery = crate::persistence::SavedDraft {
            id,
            target: crate::persistence::ComposerDraftTarget::Session { session_id },
            project_id: session.project_id,
            draft: submission.recovery_draft(),
            created_at: unix_time(),
            hidden: false,
        };
        self.state.remote_submission_drafts.push(recovery.clone());
        // This one-shot checkpoint is local only: the owning host is offline.
        if let Err(error) = self.store.save_app_state(&self.state) {
            self.state
                .remote_submission_drafts
                .retain(|draft| draft.id != id);
            return Err((error, recovery));
        }
        // The optimistic message and eventual provider event use this identity
        // so an acknowledged start can retire exactly its recovery copy.
        submission.queued_id = Some(id);
        Ok(())
    }

    /// An interactive connect attempt failed — the user asked for this, so
    /// the cause is always worth a toast, and submissions held on the host
    /// go back to their drafts.
    fn fail_interactive_remote_connect(
        &mut self,
        host: Uuid,
        error: &anyhow::Error,
        cx: &mut Context<Self>,
    ) {
        self.analytics
            .track(crate::analytics::Event::RemoteConnectFinished {
                transport: self.remote_host_transport(host),
                outcome: "failed",
            });
        self.restore_pending_remote_submissions(host, cx);
        let name = self
            .remote_host_name(host)
            .unwrap_or_else(|| "remote host".to_string());
        self.show_toast(tr!(
            "errors.remote_connect",
            name = name,
            error = error.to_string()
        ));
        cx.notify();
    }

    /// Return submissions held on a host's connect: the selected session's
    /// goes back to the live composer; every other session's becomes a
    /// saved draft so a failed connect never loses typed work. Hidden
    /// nudges restore nowhere — they were never the user's text.
    fn restore_pending_remote_submissions(&mut self, host: Uuid, cx: &mut Context<Self>) {
        let mut drafts_changed = false;
        for (session_id, submission) in self
            .pending_remote_submissions
            .remove(&host)
            .unwrap_or_default()
        {
            if submission.from_durable_queue {
                self.park_unconfirmed_follow_up(session_id, submission);
                continue;
            }
            if self.state.selected_session == Some(session_id) {
                self.restore_composer_submission(session_id, submission, cx);
                continue;
            }
            if submission.hidden {
                continue;
            }
            let draft = submission.recovery_draft();
            if !draft.is_empty() {
                self.composer_drafts.set(
                    crate::persistence::ComposerDraftKey::Session(session_id),
                    draft,
                );
                drafts_changed = true;
            }
        }
        if drafts_changed {
            self.schedule_composer_draft_save(cx);
        }
    }

    /// Save a remote host record and start its connect loop.
    pub(super) fn add_remote_host(
        &mut self,
        name: String,
        address: String,
        token: String,
        ssh_destination: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let host = waku_client::persistence::RemoteHost {
            id: Uuid::new_v4(),
            name,
            address,
            token,
            ssh_destination,
        };
        self.state.remote_hosts.push(host.clone());
        self.save();
        let host_id = host.id;
        self.connect_remote_host(host, cx);
        // Saving a host is use: a fresh record has no catalog rows to carry
        // a trigger, so the save itself runs the interactive attempt that
        // can authenticate and accept a first-contact host key.
        self.use_remote_host(host_id, cx);
        cx.notify();
    }

    /// Re-point a host record. The id is the catalog's ownership anchor and
    /// never changes, so renames and re-addressed records keep their rows;
    /// the connect loop restarts against the new coordinates and the
    /// matched-record check retires the old loop's in-flight attempts.
    pub(super) fn update_remote_host(
        &mut self,
        host_id: Uuid,
        name: String,
        address: String,
        token: String,
        ssh_destination: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(record) = self
            .state
            .remote_hosts
            .iter_mut()
            .find(|record| record.id == host_id)
        else {
            return;
        };
        record.name = name;
        record.address = address;
        record.token = token;
        record.ssh_destination = ssh_destination;
        let record = record.clone();
        self.save();
        #[cfg(unix)]
        if let Some(link) = self.ssh_transports.remove(&host_id) {
            link.transport.shutdown();
        }
        #[cfg(unix)]
        self.ssh_repair_requests.remove(&host_id);
        self.daemons.detach_remote(host_id);
        self.remote_errors.remove(&host_id);
        self.needs_auth_hosts.remove(&host_id);
        self.interactive_connects_pending.remove(&host_id);
        self.remote_connect_triggers.remove(&host_id);
        self.restore_pending_remote_submissions(host_id, cx);
        self.connect_remote_host(record, cx);
        // New coordinates are new intent — the edit runs an interactive
        // attempt rather than waiting out the backoff.
        self.use_remote_host(host_id, cx);
        cx.notify();
    }

    /// Drop a host record: its supervisor and sync worker stop, its catalog
    /// leaves the merged lists, and its cache entry is forgotten. The remote
    /// daemon's own persisted state is untouched — re-adding the host brings
    /// the rows back.
    pub(super) fn remove_remote_host(&mut self, host: Uuid, cx: &mut Context<Self>) {
        if !self
            .state
            .remote_hosts
            .iter()
            .any(|record| record.id == host)
        {
            return;
        }
        self.state.remote_hosts.retain(|record| record.id != host);
        if self
            .remote_host_editor
            .as_ref()
            .is_some_and(|editor| editor.id == Some(host))
        {
            self.remote_host_editor = None;
        }
        self.save();

        let remote = waku_client::DaemonKey::Remote(host);
        let removed_sessions = self
            .state
            .sessions
            .iter()
            .filter(|session| self.daemons.session_owner(session.id) == remote)
            .map(|session| session.id)
            .collect::<Vec<_>>();
        self.state
            .sessions
            .retain(|session| self.daemons.session_owner(session.id) != remote);
        self.state
            .projects
            .retain(|project| self.daemons.project_owner(project.id) != remote);
        self.daemons.remove_remote(host);
        #[cfg(unix)]
        if let Some(link) = self.ssh_transports.remove(&host) {
            cx.background_executor()
                .spawn(async move { link.transport.shutdown() })
                .detach();
        }
        self.remote_daemon_settings.remove(&host);
        // Every probe answer the host left behind goes with it — the next
        // connect re-detects from scratch rather than trusting a stale
        // catalog.
        self.probes.remove(&remote);
        self.provider_model_discoveries
            .retain(|(key, _)| *key != remote);
        self.provider_model_discoveries_pending
            .retain(|(key, _)| *key != remote);
        self.provider_versions.retain(|(key, _), _| *key != remote);
        self.provider_version_probes_pending
            .retain(|(key, _)| *key != remote);
        self.provider_detection_remaining.remove(&remote);
        self.provider_detection_checked_at.remove(&remote);
        self.provider_detection_pending.remove(&remote);
        self.remote_errors.remove(&host);
        self.needs_auth_hosts.remove(&host);
        self.remote_hosts_seen_online.remove(&host);
        self.interactive_connects_pending.remove(&host);
        self.remote_connect_triggers.remove(&host);
        #[cfg(unix)]
        self.ssh_repair_requests.remove(&host);
        self.restore_pending_remote_submissions(host, cx);
        self.remote_catalogs.remove(&host);
        self.save_remote_catalogs();
        if self.skills_catalogs.remove(&remote).is_some() {
            self.rebuild_skills_catalog();
        }
        if self.usage_history_parts.remove(&remote).is_some() {
            self.rebuild_usage_history();
        }

        for session_id in &removed_sessions {
            self.runtime_attach_pending.remove(session_id);
            self.runtime_attach_misses.remove(session_id);
            self.pending_runtime_resumes.remove(session_id);
            self.runtimes.remove(session_id);
            self.background_work.remove(session_id);
            self.remove_right_panel_session_state(*session_id, cx);
            self.task_switcher.remove(*session_id);
            self.project_switcher.session_removed(*session_id);
            self.transcript_scroll_positions.remove(session_id);
        }
        // Removed chats' scratchpads go with them — this also pauses the
        // mic when a departing session held the tap.
        self.sync_voice_scratchpad_capture(cx);
        if self
            .state
            .selected_session
            .is_some_and(|selected| removed_sessions.contains(&selected))
        {
            self.state.selected_session = None;
            self.sync_voice_scratchpad_capture(cx);
            self.sync_right_panel_owner(cx);
        }
        if self.state.selected_project.is_some_and(|selected| {
            !self
                .state
                .projects
                .iter()
                .any(|project| project.id == selected)
        }) {
            self.state.selected_project = self.state.projects.first().map(|project| project.id);
        }
        self.remove_remote_boss(host, cx);
        cx.notify();
    }

    /// The transport a saved host record connects over — `"ssh"` when it
    /// carries a destination, `"direct"` for a websocket host.
    fn remote_host_transport(&self, host: Uuid) -> &'static str {
        self.state
            .remote_hosts
            .iter()
            .find(|record| record.id == host)
            .filter(|record| record.ssh_destination.is_some())
            .map_or("direct", |_| "ssh")
    }

    /// Display label for a host id — the saved name, for sidebar grouping and
    /// settings rows.
    pub(super) fn remote_host_name(&self, host: Uuid) -> Option<String> {
        self.state
            .remote_hosts
            .iter()
            .find(|record| record.id == host)
            .map(|record| record.name.clone())
    }

    /// Whether the host's supervisor is registered and answering — its
    /// catalog may still be showing cached rows when this is false.
    pub(super) fn remote_host_connected(&self, host: Uuid) -> bool {
        self.daemons
            .supervisor(waku_client::DaemonKey::Remote(host))
            .is_some_and(|supervisor| supervisor.is_connected())
    }

    /// Whether the host's tasks belong in the sidebar: while it is
    /// connected, or after a drop once it has been online this app session.
    /// A host that has never connected this session hides its tasks.
    pub(super) fn remote_host_tasks_visible(&self, host: Uuid) -> bool {
        self.remote_host_connected(host) || self.remote_hosts_seen_online.contains(&host)
    }

    /// Keep the ssh channel under a connected host alive: while the record
    /// and transport exist and the host is in use, verify the ControlMaster
    /// and re-run provisioning plus the forward when it died. Repairs run
    /// in batch mode so they can never prompt — a use trigger upgrades one
    /// to interactive, which is the only way a repair may ask for auth. The
    /// supervisor reconnects its client on its own once the forward is back.
    #[cfg(unix)]
    fn watch_ssh_transport(&mut self, host_id: Uuid, cx: &mut Context<Self>) {
        let interactive_permit = self.ssh_interactive_permit.clone();
        cx.spawn(async move |waku, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                let Some((link, interactive, in_use, daemon_connected)) = waku
                    .update(cx, |waku, _| {
                        waku.ssh_transports.get(&host_id).cloned().map(|link| {
                            let interactive = waku.ssh_repair_requests.contains(&host_id);
                            (
                                link,
                                interactive,
                                interactive || waku.remote_host_in_use(host_id),
                                waku.remote_host_connected(host_id),
                            )
                        })
                    })
                    .ok()
                    .flatten()
                else {
                    return;
                };
                if !in_use {
                    continue;
                }
                let repaired = if interactive {
                    let _permit = interactive_permit.lock().await;
                    let current = waku
                        .update(cx, |waku, _| {
                            if waku.ssh_transports.contains_key(&host_id) {
                                waku.ssh_active_interactive = Some(host_id);
                                waku.ssh_prompt_cancelled = false;
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !current {
                        continue;
                    }
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            if daemon_connected && link.transport.master_alive() {
                                return Ok(());
                            }
                            link.transport
                                .restore_forward(crate::ssh::SshAuth::Interactive, link.local_port)
                        })
                        .await;
                    let _ = waku.update(cx, |waku, cx| {
                        waku.ssh_active_interactive = None;
                        waku.drain_ssh_prompts(cx);
                        waku.ssh_repair_requests.remove(&host_id);
                    });
                    result
                } else {
                    cx.background_executor()
                        .spawn(async move {
                            if daemon_connected && link.transport.master_alive() {
                                return Ok(());
                            }
                            link.transport
                                .restore_forward(crate::ssh::SshAuth::Batch, link.local_port)
                        })
                        .await
                };
                if let Err(error) = repaired {
                    let keep = waku
                        .update(cx, |waku, cx| {
                            let current = waku.ssh_transports.contains_key(&host_id);
                            if current {
                                waku.remote_errors.insert(host_id, format!("{error:#}"));
                                if interactive {
                                    waku.fail_interactive_remote_connect(host_id, &error, cx);
                                }
                                cx.notify();
                            }
                            current
                        })
                        .unwrap_or(false);
                    if !keep {
                        return;
                    }
                } else {
                    let _ = waku.update(cx, |waku, cx| {
                        if waku.remote_errors.remove(&host_id).is_some() {
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    /// Start the askpass responder thread and its UI pump once. ssh invokes
    /// the helper script for passwords and key passphrases; each request
    /// becomes a modal prompt on the entity.
    #[cfg(unix)]
    fn ensure_askpass_responder(&mut self, cx: &mut Context<Self>) {
        if self.ssh_askpass_started {
            return;
        }
        self.ssh_askpass_started = true;
        if let Err(error) = crate::ssh::prepare_askpass() {
            eprintln!("could not prepare ssh askpass helper: {error:#}");
            return;
        }
        let (tx, rx) = smol::channel::unbounded::<crate::ssh::SshAskpassRequest>();
        std::thread::Builder::new()
            .name("waku-ssh-askpass".into())
            .spawn(move || crate::ssh::askpass_responder_loop(tx))
            .ok();
        cx.spawn(async move |waku, cx| {
            while let Ok(request) = rx.recv().await {
                let _ = waku.update(cx, |waku, cx| waku.present_ssh_prompt(request, cx));
            }
        })
        .detach();
    }

    /// Queue ssh's prompt text. The input entity is created lazily by the
    /// dialog's render path, which owns a `Window`. A request is only
    /// honored while an interactive attempt owns the prompt slot — anything
    /// else (a cancelled attempt's ssh still finishing, a stray child) gets
    /// an empty answer so it fails instead of hanging on a stale modal.
    #[cfg(unix)]
    fn present_ssh_prompt(
        &mut self,
        request: crate::ssh::SshAskpassRequest,
        cx: &mut Context<Self>,
    ) {
        if self.ssh_active_interactive.is_none() || self.ssh_prompt_cancelled {
            cx.background_executor()
                .spawn(async move {
                    let _ = request.answer("");
                })
                .detach();
            return;
        }
        self.pending_ssh_prompts.push_back(SshPrompt {
            prompt: request.prompt.clone(),
            request,
            input: None,
        });
        cx.notify();
    }

    /// Auto-answer every queued askpass request with an empty line so the
    /// waiting ssh child fails instead of hanging on a superseded prompt.
    #[cfg(unix)]
    fn drain_ssh_prompts(&mut self, cx: &mut Context<Self>) {
        while let Some(prompt) = self.pending_ssh_prompts.pop_front() {
            let request = prompt.request;
            cx.background_executor()
                .spawn(async move {
                    let _ = request.answer("");
                })
                .detach();
        }
    }

    /// Deliver the answer — or an empty line when cancelled — to the waiting
    /// askpass helper and close the prompt. A cancel latches the host
    /// needs-auth: nothing may prompt for it again until the next use, and
    /// this attempt's queued requests are drained rather than re-asked.
    #[cfg(unix)]
    pub(super) fn answer_ssh_prompt(&mut self, cancel: bool, cx: &mut Context<Self>) {
        let Some(prompt) = self.pending_ssh_prompts.pop_front() else {
            return;
        };
        if cancel {
            self.ssh_prompt_cancelled = true;
            if let Some(host) = self.ssh_active_interactive {
                self.needs_auth_hosts.insert(host);
            }
            self.drain_ssh_prompts(cx);
        }
        let answer = if cancel {
            String::new()
        } else {
            prompt
                .input
                .as_ref()
                .map(|input| input.read(cx).content().to_owned())
                .unwrap_or_default()
        };
        cx.background_executor()
            .spawn(async move {
                let _ = prompt.request.answer(&answer);
            })
            .detach();
        cx.notify();
    }

    /// Which remote host owns a session, for badge/label lookups.
    pub(super) fn session_host(&self, session_id: Uuid) -> waku_client::DaemonKey {
        self.daemons.session_owner(session_id)
    }

    /// Which remote host owns a project, for badge/label lookups.
    pub(super) fn project_host(&self, project_id: Uuid) -> waku_client::DaemonKey {
        self.daemons.project_owner(project_id)
    }

    fn finish_runtime_attachment(
        &mut self,
        session_id: Uuid,
        result: anyhow::Result<Option<PreparedDriver>>,
        cx: &mut Context<Self>,
    ) {
        if !self.runtime_attach_pending.remove(&session_id) {
            return;
        }
        match result {
            Ok(Some(prepared)) => {
                self.runtime_attach_misses.remove(&session_id);
                self.pending_runtime_resumes.remove(&session_id);
                let Some(index) = self
                    .state
                    .sessions
                    .iter()
                    .position(|candidate| candidate.id == session_id)
                else {
                    return;
                };
                if !self.runtimes.contains_key(&session_id) {
                    // A turn the daemon still reports running but never
                    // confirmed is the dropped-dispatch case outliving its
                    // own watchdog — an app restart abandons the timer, not
                    // the wedge. Re-arm it on the local projection; a session
                    // still on its skeleton has no turn history to arm from.
                    let unstarted_turn = self.state.sessions[index]
                        .turns
                        .last()
                        .filter(|turn| {
                            turn.status == TurnStatus::Running && !turn.provider_turn_started
                        })
                        .map(|turn| turn.id);
                    let boss_rows = (self.transcript_boss_chat_key().is_some()
                        && self.transcript_session_id() == Some(session_id))
                    .then(|| self.transcript_row_kinds.borrow().clone());
                    let detail_arrived = !self.state.sessions[index].detail_loaded
                        && prepared.transcript_window.is_some();
                    self.install_prepared_driver(session_id, prepared);
                    if self.pending_session_cancels.remove(&session_id) {
                        self.cancel_session_turn(session_id, cx);
                    }
                    self.watch_unstarted_turn(session_id, unstarted_turn, cx);
                    if self.transcript_session_id() == Some(session_id) {
                        if let Some(previous) = boss_rows {
                            self.splice_transcript_rows_after_visibility_change(&previous);
                        } else if detail_arrived {
                            self.reset_transcript_after_refresh(session_id, cx);
                        }
                    }
                    cx.notify();
                }
            }
            Ok(None) => {
                // Stop must settle the fresh turn, not the retained page
                // that is about to be replaced. Hydration retries attachment.
                if self.pending_session_cancels.contains(&session_id)
                    && self.session_hydrations.contains(session_id)
                {
                    return;
                }
                if self.pending_session_cancels.remove(&session_id) {
                    self.cancel_session_turn(session_id, cx);
                    return;
                }
                // A delayed busy catalog row can outlive a local Stop.
                // Once the daemon confirms there is no owner, don't use
                // that row to start another recovery of the stopped turn.
                let session = self.state.sessions.iter().find(|s| s.id == session_id);
                let busy = session.is_some_and(AgentSession::is_busy);
                if busy && session.is_some_and(Self::latest_turn_was_user_stopped) {
                    self.runtime_attach_misses.remove(&session_id);
                    self.pending_runtime_resumes.remove(&session_id);
                    self.interrupt_orphaned_runtime(session_id, cx);
                    return;
                }
                if !busy {
                    if matches!(
                        self.pending_runtime_resumes.get(&session_id),
                        Some(RuntimeResume::Loading(_))
                    ) {
                        self.pending_runtime_resumes.remove(&session_id);
                    }
                    self.runtime_attach_misses.remove(&session_id);
                    return;
                }
                let misses = self.runtime_attach_misses.entry(session_id).or_default();
                *misses = misses.saturating_add(1);
                if *misses < MAX_RUNTIME_ATTACH_MISSES {
                    cx.spawn(async move |waku, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                        let _ = waku.update(cx, |waku, cx| {
                            waku.start_runtime_attachment(session_id, cx);
                        });
                    })
                    .detach();
                } else if !self.resume_lost_runtime(session_id, cx) {
                    self.interrupt_orphaned_runtime(session_id, cx);
                }
            }
            Err(error) => {
                eprintln!("could not attach desktop to daemon session {session_id}: {error:#}");
            }
        }
    }

    pub(super) fn interrupt_orphaned_runtime(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        // No runtime survives this interrupt, so nothing is draining.
        self.cancel_drains.remove(&session_id);
        let project_paths = self
            .state
            .projects
            .iter()
            .map(|project| (project.id, project.path.clone()))
            .collect::<HashMap<_, _>>();
        let detail_current = !self.stale_task_details.contains(&session_id);
        let capture_checkpoints = self.session_captures_git_checkpoints(session_id);

        let mut checkpoint = None;
        if let Some(session) = self.state.session_mut(session_id) {
            if !session.status.is_busy() {
                return;
            }
            session.status = SessionStatus::Idle;
            let interrupted_turn_count = session
                .turns
                .last_mut()
                .filter(|turn| turn.status == TurnStatus::Running)
                .map(|turn| {
                    turn.status = TurnStatus::Interrupted;
                    turn.interruption = Some(waku_protocol::model::TurnInterruption::Daemon);
                    turn.completed_at = Some(unix_time());
                    turn.turn_count
                });
            if let Some(turn_count) = interrupted_turn_count {
                let skip_checkpoint = session.turns.last().is_some_and(|turn| {
                    interrupted_planning_turn_has_no_file_changes(session, turn.id, detail_current)
                });
                if capture_checkpoints && !skip_checkpoint {
                    let project_path = session
                        .workspace
                        .path()
                        .map(Path::to_path_buf)
                        .or_else(|| project_paths.get(&session.project_id).cloned());
                    checkpoint = project_path.and_then(|project_path| {
                        waku_protocol::TurnCheckpointIdentity::for_turn(session, turn_count).map(
                            |identity| PendingCheckpointCapture {
                                session_id,
                                identity,
                                turn_count,
                                project_path,
                                untouched: false,
                            },
                        )
                    });
                }
            }
            for message in &mut session.messages {
                message.streaming = false;
            }
            for block in &mut session.transcript_blocks {
                block.activities.retain(|activity| {
                    activity
                        .reasoning
                        .as_ref()
                        .is_none_or(|reasoning| !reasoning.content.trim().is_empty())
                });
                for activity in &mut block.activities {
                    activity.complete = true;
                }
            }
            session
                .transcript_blocks
                .retain(|block| !block.activities.is_empty());
        }
        if let Some(checkpoint) = checkpoint {
            self.pending_checkpoint_captures.push(checkpoint);
            self.start_pending_checkpoint_captures(cx);
        }
        if self.transcript_session_id() == Some(session_id) {
            self.reset_transcript_after_refresh(session_id, cx);
        }
        self.save();
        cx.notify();
    }

    /// Arms the [`UNSTARTED_TURN_TIMEOUT`] check for a prompt just handed to
    /// the driver. The timer re-reads the turn at fire time, so a confirmed
    /// or settled turn makes it a no-op.
    fn watch_unstarted_turn(
        &mut self,
        session_id: Uuid,
        turn_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let Some(turn_id) = turn_id else {
            return;
        };
        // Devin owns separate startup and post-dispatch deadlines in its ACP
        // driver. Absence of TurnStarted alone does not prove non-delivery.
        if self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && session.provider == ProviderKind::Devin)
        {
            return;
        }
        cx.spawn(async move |waku, cx| {
            cx.background_executor().timer(UNSTARTED_TURN_TIMEOUT).await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.settle_unstarted_turn(session_id, turn_id, cx);
            });
        })
        .detach();
    }

    /// The watchdog's check: the prompt this turn was opened for never drew
    /// a `TurnStarted`, so nothing on the provider side is running it. Settle
    /// the turn interrupted and say so — an indefinite spinner would let the
    /// user believe the agent is working when the message went nowhere.
    fn settle_unstarted_turn(&mut self, session_id: Uuid, turn_id: Uuid, cx: &mut Context<Self>) {
        let stuck = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| {
                session.turns.last().is_some_and(|turn| {
                    turn.id == turn_id
                        && turn.status == TurnStatus::Running
                        && !turn.provider_turn_started
                })
            });
        if !stuck {
            return;
        }
        // A dispatch that unblocks late would start the turn untracked; the
        // cancel queues behind it on the daemon's mailbox and shuts it down.
        if let Some(runtime) = self.runtimes.get(&session_id) {
            runtime.driver.cancel();
        }
        eprintln!("task {session_id} turn {turn_id}: prompt delivery confirmation timed out");
        self.fail_unstarted_turn(
            session_id,
            turn_id,
            tr!("session.prompt_not_delivered"),
            crate::analytics::TurnOutcome::Failed,
            cx,
        );
    }

    fn fail_unstarted_turn(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        message: String,
        outcome: crate::analytics::TurnOutcome,
        cx: &mut Context<Self>,
    ) {
        if !self
            .state
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .is_some_and(|session| {
                session.turns.last().is_some_and(|turn| {
                    turn.id == turn_id
                        && turn.status == TurnStatus::Running
                        && !turn.provider_turn_started
                })
            })
        {
            return;
        }
        // The notice lands while the turn is still active so it reads as the
        // turn's answer — the message it was opened for never arrived.
        if let Some(session) = self.state.session_mut(session_id) {
            session.push_notice_message(
                MessageRole::Assistant,
                message,
                TranscriptNotice::Status {
                    kind: TranscriptNoticeStatus::Error,
                },
            );
        }
        self.finish_active_turn_with_analytics(session_id, TurnStatus::Failed, outcome);
        if let Some(session) = self.state.session_mut(session_id) {
            if session.status.is_busy() {
                session.status = SessionStatus::Idle;
            }
            for message in &mut session.messages {
                message.streaming = false;
            }
            session.updated_at = unix_time();
        }
        self.state.mark_session_dirty(session_id);
        signal_event_pump(&self.event_wake_tx);
        if self.transcript_session_id() == Some(session_id) {
            self.reset_transcript_after_refresh(session_id, cx);
        }
        self.save();
        cx.notify();
    }

    /// The daemon owning this session's runtime restarted and killed the
    /// provider process with it. Load the tail before deciding eligibility,
    /// then use the composer's hidden continuation. Only the daemon's prompt
    /// acknowledgement counts as a resume.
    ///
    /// Bounded by [`MAX_RUNTIME_AUTO_RESUMES`]: a daemon that keeps dying on
    /// the resumed prompt must not loop continuations forever. The count
    /// resets when a turn completes, so only consecutive failures stop it.
    /// Returns false when the session is ineligible and the caller should
    /// run the ordinary loss handling instead.
    pub(super) fn resume_lost_runtime(&mut self, session_id: Uuid, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.state.sessions.iter().find(|s| s.id == session_id) else {
            return false;
        };
        let turn = session.active_turn_id();
        let recovering = match self.pending_runtime_resumes.get(&session_id) {
            Some(RuntimeResume::Loading(_)) => true,
            Some(_) => return true,
            None => false,
        };
        // A parked page may omit the running turn entirely. Keep the busy
        // projection until hydration completes and attachment is retried.
        if session.is_busy()
            && !session.incognito
            && (!session.boss_managed || self.transcript_views.contains_key(&session_id))
            && !self.session_hydrations.is_oversized(session_id)
            && (self.session_hydrations.contains(session_id)
                || !self.session_detail_is_ready(session)
                || self
                    .transcript_views
                    .get(&session_id)
                    .is_some_and(|view| view.has_more_after)
                || (!recovering
                    && (self.transcript_views.contains_key(&session_id)
                        || self.stale_task_details.contains(&session_id))))
        {
            self.pending_runtime_resumes
                .entry(session_id)
                .or_insert(RuntimeResume::Loading(turn));
            self.runtime_attach_misses
                .insert(session_id, MAX_RUNTIME_ATTACH_MISSES);
            self.stale_task_details.insert(session_id);
            self.ensure_session_loaded(session_id, cx);
            return true;
        }
        self.runtime_attach_misses.remove(&session_id);
        if let Some(RuntimeResume::Loading(Some(expected))) =
            self.pending_runtime_resumes.remove(&session_id)
            && turn.is_some_and(|current| current != expected)
        {
            // A different turn owns the task now. Never interrupt it.
            return true;
        }
        if !session_resume_eligible(session)
            || !self.session_detail_is_ready(session)
            || session.archived_at.is_some()
            || session.quarantined
            || self.qa_window.is_some()
            || self.pending_session_cancels.contains(&session_id)
            || self.provider_switch_in_flight.contains(&session_id)
            || self.runtime_submission_checks.contains_key(&session_id)
            || self.runtime_attach_pending.contains(&session_id)
            || self.submission_preparations.contains(&session_id)
            || self.control_runtime_starts.contains(&session_id)
            || self.worktree_move_pending.contains(&session_id)
            || self.response_fork_preparations.contains_key(&session_id)
        {
            return false;
        }
        if self
            .runtime_auto_resumes
            .get(&session_id)
            .copied()
            .unwrap_or_default()
            >= MAX_RUNTIME_AUTO_RESUMES
        {
            return false;
        }
        self.interrupt_orphaned_runtime(session_id, cx);
        self.pending_runtime_resumes.insert(
            session_id,
            RuntimeResume::Ready(turn.expect("eligible running turn")),
        );
        self.submit_composer_submission_to(session_id, ComposerSubmission::hidden_continue(), cx);
        true
    }

    fn ready_runtime_resume(&self, session_id: Uuid) -> Option<Uuid> {
        match self.pending_runtime_resumes.get(&session_id) {
            Some(RuntimeResume::Ready(turn)) => Some(*turn),
            _ => None,
        }
    }

    fn note_runtime_resumed(&mut self, session_id: Uuid) {
        *self.runtime_auto_resumes.entry(session_id).or_default() += 1;
        if let Some(episode) = self.daemon_recovery_episode.as_mut()
            && episode.key == self.daemons.session_owner(session_id)
        {
            episode.sessions_resumed += 1;
        }
        if let Some(session) = self.state.session_mut(session_id) {
            session.push_message(
                MessageRole::System,
                tr!("session.daemon_restarted_resuming"),
            );
            session.updated_at = unix_time();
        }
        self.state.mark_session_dirty(session_id);
        signal_event_pump(&self.event_wake_tx);
    }

    pub fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus()
    }

    pub(super) fn selected_project(&self) -> Option<&Project> {
        let id = self.state.selected_project?;
        self.state
            .projects
            .iter()
            .find(|project| project.id == id)
            .or_else(|| self.boss_ui.projects.get(&id))
    }

    pub(super) fn selected_session(&self) -> Option<&AgentSession> {
        let id = self.state.selected_session?;
        self.state.sessions.iter().find(|session| session.id == id)
    }

    pub(super) fn session_incognito(&self, session_id: Uuid) -> bool {
        self.state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| session.incognito)
    }

    /// Whether the session is a temporary chat: an unstarted incognito
    /// draft parked on a projectless workspace — the picker row's product.
    /// A draft `/incognito`'d on a real project is not one: its flag is a
    /// deliberate choice that survives a project move, while a temporary
    /// chat's retires wherever a pick lands the draft.
    pub(super) fn is_temporary_chat_draft(&self, session_id: Uuid) -> bool {
        self.state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| {
                session.incognito
                    && !session.has_started()
                    && self
                        .state
                        .projects
                        .iter()
                        .any(|project| project.id == session.project_id && project.is_projectless())
            })
    }

    fn active_turn_finished_event(
        &self,
        session_id: Uuid,
        outcome: crate::analytics::TurnOutcome,
    ) -> Option<crate::analytics::Event> {
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)?;
        let turn = session
            .turns
            .last()
            .filter(|turn| turn.status == TurnStatus::Running)?;
        Some(crate::analytics::Event::TurnFinished {
            provider: session.provider.id(),
            turn_number: turn.turn_count,
            outcome,
            duration_seconds: unix_time().saturating_sub(turn.started_at),
        })
    }

    /// Completes a persisted turn and emits its anonymous outcome exactly
    /// once. All production turn-settlement paths go through this seam.
    pub(super) fn finish_active_turn_with_analytics(
        &mut self,
        session_id: Uuid,
        status: TurnStatus,
        outcome: crate::analytics::TurnOutcome,
    ) -> Option<(Uuid, usize)> {
        let event = self.active_turn_finished_event(session_id, outcome);
        let result = self
            .state
            .session_mut(session_id)?
            .finish_active_turn(status);
        if result.is_some()
            && let Some(event) = event
        {
            self.analytics.track(event);
        }
        if result.is_some() {
            self.weekly.answered(session_id);
        }
        if result.is_some() && status != TurnStatus::Interrupted {
            if !self.session_incognito(session_id)
                && let Some(turn) = self.state.session_mut(session_id)?.turns.last()
            {
                let visible = self
                    .task_read_visits
                    .iter()
                    .flatten()
                    .any(|(id, _, _, _)| *id == session_id);
                self.weekly.finish(
                    session_id,
                    turn.started_at,
                    status == TurnStatus::Completed,
                    visible,
                );
            }
            self.mark_unseen_turn_settled(session_id, status);
        }
        result
    }

    /// A turn that settled off-screen earns an unread dot in the sidebar's
    /// status slot and a GoToNextUnreadCompletion candidate until the task
    /// is activated. Interrupted turns are user-driven stops, not completions,
    /// so the caller's status filter keeps them out. A settle on screen
    /// stamps nothing — but ⌘⇧D remembers it: parking a task whose turn
    /// finished while it was selected restores the unread marker.
    fn mark_unseen_turn_settled(&mut self, session_id: Uuid, status: TurnStatus) {
        if self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| {
                session.internal_research
                    || (status == TurnStatus::Completed && self.boss_owns_completion_alert(session))
                    || session.thread_goal.as_ref().is_some_and(|goal| {
                        goal.status == crate::model::ThreadGoalStatus::Active
                    })
            })
        {
            return;
        }
        if sidebar::sidebar_session_selected(
            self.state.selected_session,
            self.pending_session_activation
                .map(|pending| pending.session_id),
            session_id,
        ) {
            self.turn_settled_while_visible = Some(session_id);
            return;
        }
        self.unread_sweep_visited.remove(&session_id);
        self.state
            .unseen_completions
            .insert(session_id, unix_time());
    }

    /// Records a failed submission that is about to be unwound and therefore
    /// will not remain as a persisted turn.
    pub(super) fn track_active_turn_outcome(
        &self,
        session_id: Uuid,
        outcome: crate::analytics::TurnOutcome,
    ) {
        if let Some(event) = self.active_turn_finished_event(session_id, outcome) {
            self.analytics.track(event);
        }
    }

    /// The directory every filesystem and provider operation for `session`
    /// must use. A not-yet-materialized worktree draft deliberately reads the
    /// local checkout until its first submission creates the isolated copy.
    pub(super) fn workspace_path_for_session<'a>(
        &'a self,
        session: &'a AgentSession,
    ) -> Option<&'a std::path::Path> {
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .or_else(|| self.boss_ui.projects.get(&session.project_id))?;
        Some(session.workspace.path().unwrap_or(&project.path))
    }

    pub(super) fn selected_workspace_path(&self) -> Option<&std::path::Path> {
        let session = self.selected_session()?;
        self.workspace_path_for_session(session)
    }

    /// Which file set `workspace`'s `@` index and file finder name. A
    /// new-worktree draft has no files of its own yet, so its index reads
    /// the committed tree at the base it will be created from — never the
    /// ordinary checkout, which can sit on any branch.
    pub(super) fn workspace_files_listing(
        workspace: &SessionWorkspace,
    ) -> waku_protocol::workspace::ProjectFilesListing {
        match workspace {
            SessionWorkspace::NewWorktree { base_branch } => {
                waku_protocol::workspace::ProjectFilesListing::BaseRef {
                    base_ref: base_branch.clone(),
                }
            }
            _ => waku_protocol::workspace::ProjectFilesListing::WorkingTree,
        }
    }

    /// The `mention_files` key for `session`: its workspace root plus the
    /// listing that describes it.
    pub(super) fn mention_files_key(
        &self,
        session: &AgentSession,
    ) -> Option<(PathBuf, waku_protocol::workspace::ProjectFilesListing)> {
        let path = self.workspace_path_for_session(session)?.to_path_buf();
        Some((path, Self::workspace_files_listing(&session.workspace)))
    }

    /// Marks the session for the next save; see `PersistedState::session_mut`.
    pub(super) fn selected_session_mut(&mut self) -> Option<&mut AgentSession> {
        let id = self.state.selected_session?;
        self.state.session_mut(id)
    }

    pub(super) fn selected_runtime(&self) -> Option<&SessionRuntime> {
        self.runtimes.get(&self.state.selected_session?)
    }

    /// One daemon's probe list — the local daemon's entry is seeded at
    /// startup; a remote host's appears once its first detection answers.
    /// An absent entry means the host has not reported, not that nothing is
    /// installed.
    pub(super) fn probes_on<'a>(
        probes: &'a HashMap<waku_client::DaemonKey, Vec<ProviderProbe>>,
        key: waku_client::DaemonKey,
    ) -> &'a [ProviderProbe] {
        probes.get(&key).map(Vec::as_slice).unwrap_or_default()
    }

    /// The local daemon's probe for a provider — for surfaces that describe
    /// this machine (the Providers settings page, local-only helpers).
    /// Session-scoped callers use [`Self::provider_probe_on`] with the
    /// session's owner instead.
    pub(super) fn provider_probe(&self, provider: ProviderKind) -> Option<&ProviderProbe> {
        self.provider_probe_on(waku_client::DaemonKey::Local, provider)
    }

    pub(super) fn provider_probe_on(
        &self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
    ) -> Option<&ProviderProbe> {
        Self::probes_on(&self.probes, key)
            .iter()
            .find(|probe| probe.provider == provider)
    }

    /// The binary overrides detection should send to a daemon's probe — the
    /// remote mirror's own overrides for a host, so a local path is never
    /// asked for on another machine.
    fn provider_overrides_for_key(
        &self,
        key: waku_client::DaemonKey,
    ) -> HashMap<ProviderKind, String> {
        match key {
            waku_client::DaemonKey::Local => self.state.provider_binary_overrides.clone(),
            waku_client::DaemonKey::Remote(host) => self
                .remote_daemon_settings
                .get(&host)
                .map(|settings| settings.provider_binary_overrides.clone())
                .or_else(|| {
                    self.daemons
                        .supervisor(key)
                        .map(|supervisor| supervisor.settings().provider_binary_overrides)
                })
                .unwrap_or_default(),
        }
    }

    fn request_provider_model_discovery_on(
        &mut self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
    ) {
        if !provider.supports_model_discovery()
            || self.provider_model_discoveries.contains(&(key, provider))
        {
            return;
        }
        let Some(probe) = self
            .provider_probe_on(key, provider)
            .filter(|probe| probe.installed)
            .cloned()
        else {
            return;
        };
        self.provider_model_discoveries.insert((key, provider));
        self.provider_model_discoveries_pending
            .insert((key, provider));
        let provider_probe_tx = self.provider_probe_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        let Some(daemon) = self.daemons.supervisor(key) else {
            self.provider_model_discoveries.remove(&(key, provider));
            self.provider_model_discoveries_pending
                .remove(&(key, provider));
            return;
        };
        let binary_override = self.provider_overrides_for_key(key).get(&provider).cloned();
        let client = daemon.client();
        if std::thread::Builder::new()
            .name(format!("waku-{}-model-discovery", provider.id()))
            .spawn(move || {
                let discovered = match client.request(
                    Uuid::nil(),
                    Uuid::nil(),
                    waku_client::Command::ProbeProvider {
                        provider,
                        binary_override,
                        discover_models: true,
                        probe_version: false,
                    },
                ) {
                    Ok(waku_client::ResponsePayload::ProviderProbe { probe, .. }) => probe,
                    _ => probe,
                };
                if provider_probe_tx.send((key, discovered)).is_ok() {
                    signal_event_pump(&event_wake);
                }
            })
            .is_err()
        {
            self.provider_model_discoveries.remove(&(key, provider));
            self.provider_model_discoveries_pending
                .remove(&(key, provider));
        }
    }

    /// Re-run one provider's model-owned catalog discovery, for selectors whose
    /// contents can change while Goddard stays open — models the user just
    /// authored in a provider's config, or DeepSeek's custom agent presets.
    /// The stale catalog stays on screen until the fresh probe lands, so an
    /// open menu never blanks into a loading state while it refreshes.
    pub(super) fn refresh_provider_model_discovery(&mut self, provider: ProviderKind) {
        self.refresh_provider_model_discovery_on(waku_client::DaemonKey::Local, provider);
    }

    pub(super) fn refresh_provider_model_discovery_on(
        &mut self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
    ) {
        if self
            .provider_model_discoveries_pending
            .contains(&(key, provider))
        {
            return;
        }
        self.provider_model_discoveries.remove(&(key, provider));
        self.request_provider_model_discovery_on(key, provider);
    }

    /// Ask every installed CLI for its version, one short-lived subprocess per
    /// provider on its own thread. Answers land in `provider_versions` through
    /// the drain loop; render reads only that map.
    fn request_provider_version_probes_on(&mut self, key: waku_client::DaemonKey) {
        let targets = Self::probes_on(&self.probes, key)
            .iter()
            .filter(|probe| probe.installed)
            .map(|probe| probe.provider)
            .collect::<Vec<_>>();
        for provider in targets {
            if !self.provider_version_probes_pending.insert((key, provider)) {
                continue;
            }
            let provider_version_tx = self.provider_version_tx.clone();
            let event_wake = self.event_wake_tx.clone();
            let Some(daemon) = self.daemons.supervisor(key) else {
                self.provider_version_probes_pending
                    .remove(&(key, provider));
                continue;
            };
            let binary_override = self.provider_overrides_for_key(key).get(&provider).cloned();
            let client = daemon.client();
            if std::thread::Builder::new()
                .name(format!("waku-{}-version-probe", provider.id()))
                .spawn(move || {
                    let version = match client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::ProbeProvider {
                            provider,
                            binary_override,
                            discover_models: false,
                            probe_version: true,
                        },
                    ) {
                        Ok(waku_client::ResponsePayload::ProviderProbe { version, .. }) => version,
                        _ => None,
                    };
                    if provider_version_tx.send((key, provider, version)).is_ok() {
                        signal_event_pump(&event_wake);
                    }
                })
                .is_err()
            {
                self.provider_version_probes_pending
                    .remove(&(key, provider));
            }
        }
    }

    pub(super) fn drain_provider_version_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok((key, provider, version)) = self.provider_version_events.try_recv() {
            if self.daemons.supervisor(key).is_none() {
                continue;
            }
            self.provider_version_probes_pending
                .remove(&(key, provider));
            self.provider_versions.insert((key, provider), version);
            changed = true;
        }
        changed
    }

    /// Re-detect provider CLIs off-thread — every provider for the Providers
    /// page's refresh, or one whose binary override just changed. Also re-runs
    /// model discovery and version probes for whatever the detection finds
    /// installed.
    pub(super) fn refresh_provider_detection(&mut self, scope: Option<ProviderKind>) {
        // Headless fixtures cannot wake the test scheduler from the
        // detection thread this spawns.
        if cfg!(test) {
            return;
        }
        self.refresh_provider_detection_on(waku_client::DaemonKey::Local, scope);
    }

    fn refresh_provider_detection_on(
        &mut self,
        key: waku_client::DaemonKey,
        scope: Option<ProviderKind>,
    ) {
        if self
            .provider_detection_remaining
            .get(&key)
            .copied()
            .unwrap_or_default()
            > 0
        {
            // A pass is already probing. Queue the scope instead of dropping
            // it: the in-flight probes may run before the change the request
            // was meant to see — a just-finished setup install — so the
            // queued pass re-asks once this one drains.
            let pending = self.provider_detection_pending.entry(key).or_default();
            match scope {
                None => *pending = PendingProviderDetection::All,
                Some(provider) => match pending {
                    PendingProviderDetection::All => {}
                    PendingProviderDetection::Providers(set) => {
                        set.insert(provider);
                    }
                    PendingProviderDetection::None => {
                        *pending = PendingProviderDetection::Providers(HashSet::from([provider]));
                    }
                },
            }
            return;
        }
        let providers = match scope {
            Some(provider) => vec![provider],
            None => ProviderKind::ALL.to_vec(),
        };
        self.start_provider_detection_on(key, providers);
    }

    /// Spawn the detection thread for a concrete provider list and arm the
    /// bookkeeping a drain expects: the unanswered-probe count and a cleared
    /// model-discovery guard so each provider's catalog revalidates.
    fn start_provider_detection_on(
        &mut self,
        key: waku_client::DaemonKey,
        providers: Vec<ProviderKind>,
    ) {
        let Some(daemon) = self.daemons.supervisor(key) else {
            return;
        };
        self.provider_detection_remaining
            .insert(key, providers.len());
        let overrides = self.provider_overrides_for_key(key);
        let provider_detection_tx = self.provider_detection_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        let detect_providers = providers.clone();
        let client = daemon.client();
        if std::thread::Builder::new()
            .name("waku-provider-detection".into())
            .spawn(move || {
                for provider in detect_providers {
                    let response = client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::ProbeProvider {
                            provider,
                            binary_override: overrides.get(&provider).cloned(),
                            discover_models: false,
                            probe_version: false,
                        },
                    );
                    // A remote daemon that cannot answer leaves its provider
                    // unknown — `None` still counts the pass down so the
                    // drain can settle it without recording a false negative.
                    let probe = match response {
                        Ok(waku_client::ResponsePayload::ProviderProbe { probe, .. }) => {
                            Some(probe)
                        }
                        _ if key.is_remote() => None,
                        _ => Some(ProviderProbe {
                            provider,
                            installed: false,
                            path: None,
                            models: crate::model_catalog::fallback_models(provider),
                            agent_presets: crate::model_catalog::fallback_agent_presets(provider),
                        }),
                    };
                    if provider_detection_tx.send((key, probe)).is_ok() {
                        signal_event_pump(&event_wake);
                    }
                }
            })
            .is_err()
        {
            self.provider_detection_remaining.remove(&key);
            return;
        }
        // A refresh means "re-check everything about these providers":
        // clearing the per-launch guard lets each one's catalog discovery run
        // again as its detection lands below.
        for provider in providers {
            self.provider_model_discoveries.remove(&(key, provider));
        }
    }

    pub(super) fn drain_provider_detection_events(&mut self) -> bool {
        let mut changed = false;
        let mut installed_providers = Vec::new();
        let mut settled_keys = Vec::new();
        let mut probed_keys = Vec::new();
        while let Ok((key, probe)) = self.provider_detection_events.try_recv() {
            // A reply landing after the host was removed must not resurrect
            // its purged state.
            if self.daemons.supervisor(key).is_none() {
                continue;
            }
            let remaining = self.provider_detection_remaining.entry(key).or_insert(0);
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                self.provider_detection_checked_at
                    .insert(key, Instant::now());
                if !settled_keys.contains(&key) {
                    settled_keys.push(key);
                }
            }
            let Some(probe) = probe else {
                changed = true;
                continue;
            };
            if !probed_keys.contains(&key) {
                probed_keys.push(key);
            }
            let provider = probe.provider;
            let installed = probe.installed;
            // A probe answering a just-finished setup terminal is the only
            // place "did setup produce a working provider" is known. Setup
            // runs against the local daemon only, so a remote answer must
            // not consume its outcome.
            if key == waku_client::DaemonKey::Local {
                if self.provider_setup_outcomes.remove(&provider) {
                    self.analytics
                        .track(crate::analytics::Event::ProviderSetupFinished {
                            provider: provider.id(),
                            outcome: if installed {
                                "installed"
                            } else {
                                "not_detected"
                            },
                        });
                }
                if self.provider_update_outcomes.remove(&provider) {
                    self.analytics
                        .track(crate::analytics::Event::ProviderUpdateFinished {
                            provider: provider.id(),
                            outcome: if installed {
                                "installed"
                            } else {
                                "not_detected"
                            },
                        });
                }
            }
            let daemon_probes = self.probes.entry(key).or_default();
            if let Some(existing) = daemon_probes
                .iter_mut()
                .find(|existing| existing.provider == provider)
            {
                if self
                    .provider_model_discoveries_pending
                    .contains(&(key, provider))
                {
                    // A manual refresh may overlap an older live discovery.
                    // Keep that newer catalog while still accepting PATH
                    // detection from this response.
                    existing.installed = probe.installed;
                    existing.path = probe.path;
                } else {
                    *existing = probe;
                }
            } else {
                daemon_probes.push(probe);
            }
            if installed {
                installed_providers.push((key, provider));
            } else {
                self.provider_versions.remove(&(key, provider));
            }
            changed = true;
        }
        for (key, provider) in installed_providers {
            self.request_provider_model_discovery_on(key, provider);
        }
        for key in probed_keys {
            self.request_provider_version_probes_on(key);
        }
        for key in settled_keys {
            let providers = match self
                .provider_detection_pending
                .remove(&key)
                .unwrap_or_default()
            {
                PendingProviderDetection::None => Vec::new(),
                PendingProviderDetection::All => ProviderKind::ALL.to_vec(),
                PendingProviderDetection::Providers(set) => set.into_iter().collect(),
            };
            if !providers.is_empty() {
                self.start_provider_detection_on(key, providers);
            }
        }
        changed
    }

    /// The "Checked …" caption derives from `checked_at.elapsed()`, which no
    /// event recomputes — the 1 Hz maintenance tick bumps the rendered bucket
    /// so the label flips at its own boundaries instead of going stale.
    pub(super) fn maybe_refresh_provider_checked_label(&mut self, cx: &mut Context<Self>) {
        let bucket = self
            .provider_detection_checked_at
            .get(&waku_client::DaemonKey::Local)
            .map(|checked_at| settings::detection_checked_bucket(checked_at.elapsed()));
        if bucket == self.provider_checked_label_bucket {
            return;
        }
        self.provider_checked_label_bucket = bucket;
        cx.notify();
    }

    /// Whether the provider can back a new session: installed and not switched
    /// off in the Providers settings.
    pub(super) fn provider_enabled(&self, provider: ProviderKind) -> bool {
        self.provider_enabled_on(waku_client::DaemonKey::Local, provider)
    }

    /// [`Self::provider_enabled`] on a given host — its own probe and its own
    /// disable list answer instead of the local machine's.
    pub(super) fn provider_enabled_on(
        &self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
    ) -> bool {
        !self.disabled_providers_on(key).contains(&provider)
            && self
                .provider_probe_on(key, provider)
                .is_some_and(|probe| probe.installed)
    }

    /// Whether the model picker has no provider left to offer — nothing
    /// detected on this machine, or everything switched off — so the
    /// composer's trigger, the picker panel, and the send button all swap to
    /// their unavailable state.
    pub(super) fn model_picker_has_no_providers(&self) -> bool {
        let locked_provider = match self.model_picker_target {
            model_picker::ModelPickerTarget::Composer => self
                .selected_session()
                .filter(|session| session.provider_locked())
                .map(|session| session.provider),
            model_picker::ModelPickerTarget::SideChat(session_id) => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .filter(|session| session.provider_locked())
                .map(|session| session.provider),
            model_picker::ModelPickerTarget::AutomationEditor => None,
        };
        let key = self.model_picker_daemon_key();
        super::model_picker::picker_has_no_providers(
            Self::probes_on(&self.probes, key),
            self.disabled_providers_on(key),
            locked_provider,
            self.provider_detection_checked_at.contains_key(&key),
        )
    }

    pub(super) fn model_for_session<'a>(&'a self, session: &'a AgentSession) -> Option<&'a str> {
        session.model.as_deref().or_else(|| {
            self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)
                .and_then(ProviderProbe::preferred_model)
                .map(|model| model.id.as_str())
        })
    }

    pub(super) fn model_display_name(&self, provider: ProviderKind, model: Option<&str>) -> String {
        self.model_display_name_on(waku_client::DaemonKey::Local, provider, model)
    }

    /// [`Self::model_display_name`] against a host's own catalog — a remote
    /// session's models resolve against what its daemon reported.
    pub(super) fn model_display_name_on(
        &self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
        model: Option<&str>,
    ) -> String {
        let Some(model) = model else {
            return provider.short_name().to_owned();
        };
        self.provider_probe_on(key, provider)
            .and_then(|probe| probe.model(model))
            .map(|candidate| {
                candidate
                    .name_i18n
                    .as_ref()
                    .map(waku_client::WireTranslation::render)
                    .unwrap_or_else(|| candidate.name.clone())
            })
            .unwrap_or_else(|| model.to_owned())
    }

    /// The effort half of a "Model · Effort" detail label — the catalog's
    /// display label when the id is listed, else the recorded id itself.
    pub(super) fn reasoning_effort_label_on(
        &self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
        model: Option<&str>,
        effort: &str,
    ) -> String {
        model
            .and_then(|model| self.provider_probe_on(key, provider)?.model(model))
            .and_then(|metadata| {
                metadata
                    .reasoning_efforts
                    .iter()
                    .find(|option| option.id == effort)
            })
            .map(|option| {
                option
                    .label_i18n
                    .as_ref()
                    .map(waku_client::WireTranslation::render)
                    .unwrap_or_else(|| option.label.clone())
            })
            .unwrap_or_else(|| effort.to_owned())
    }

    pub(super) fn model_metadata_for_session(
        &self,
        session: &AgentSession,
    ) -> Option<&ProviderModel> {
        let model = self.model_for_session(session)?;
        self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)?
            .model(model)
    }

    pub(super) fn catalog_model_id_for_session<'a>(
        &'a self,
        session: &'a AgentSession,
    ) -> Option<&'a str> {
        self.model_metadata_for_session(session)
            .map(|model| model.id.as_str())
            .or_else(|| self.model_for_session(session))
    }

    pub(super) fn selected_transcript_blocks(&self) -> &[TranscriptBlock] {
        self.transcript_session()
            .map(|session| session.transcript_blocks.as_slice())
            .unwrap_or(&[])
    }

    pub(super) fn save(&mut self) -> bool {
        self.save_with_app_files(true)
    }

    fn save_with_app_files(&mut self, wait_for_app_files: bool) -> bool {
        self.state.sync_auto_favorite();
        self.capture_ui_state();
        self.last_stream_save = Instant::now();
        let daemon_error = if self.store.is_auxiliary() {
            None
        } else {
            self.daemon
                .update_settings(self.state.daemon_settings())
                .err()
                .map(|error| error.to_string())
        };
        // Windows can omit historical rows and lazy fields. Save them as
        // skeletons so desktop writes cannot overwrite the stored detail.
        let windowed: Vec<Uuid> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                session.detail_loaded && self.transcript_views.contains_key(&session.id)
            })
            .map(|session| session.id)
            .collect();
        for session_id in &windowed {
            if let Some(session) = self.state.session_mut(*session_id) {
                session.detail_loaded = false;
            }
        }
        let pending_metadata = self
            .sidebar_intents
            .strip_pending_task_metadata(&mut self.state);
        let save = if wait_for_app_files {
            StateStore::save
        } else {
            StateStore::save_deferred_app_files
        };
        let app_error = if self.friend_sessions.is_empty() {
            save(&self.store, &mut self.state)
                .err()
                .map(|error| error.to_string())
        } else {
            // Friend sessions are borrowed views of another daemon's
            // task state — persisting them would resurrect them locally.
            let (kept, watched): (Vec<_>, Vec<_>) = self
                .state
                .sessions
                .drain(..)
                .partition(|session| !self.friend_sessions.contains_key(&session.id));
            self.state.sessions = kept;
            let result = save(&self.store, &mut self.state)
                .err()
                .map(|error| error.to_string());
            self.state.sessions.extend(watched);
            result
        };
        for (id, edit) in pending_metadata {
            if let Some(session) = self.state.session_mut(id) {
                edit.apply(session);
            }
        }
        for session_id in &windowed {
            if let Some(session) = self.state.session_mut(*session_id) {
                session.detail_loaded = true;
            }
        }
        let app_saved = app_error.is_none();
        if let Some(error) = daemon_error.or(app_error) {
            eprintln!("could not save local state: {error}");
        } else {
            self.stream_state_dirty = false;
        }
        app_saved
    }

    /// Boss chat has no task worktree to rewind; incognito sessions leave no refs.
    pub(super) fn session_captures_git_checkpoints(&self, session_id: Uuid) -> bool {
        !self.session_incognito(session_id)
            && !self.managed_session_is_boss(self.daemons.session_owner(session_id), session_id)
    }

    fn checkpoint_capture_pending(&self, session_id: Uuid, turn_count: usize) -> bool {
        let Some(identity) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| {
                waku_protocol::TurnCheckpointIdentity::for_turn(session, turn_count)
            })
        else {
            return false;
        };
        self.checkpoint_captures_in_flight
            .contains(&(session_id, identity))
            || self
                .pending_checkpoint_captures
                .iter()
                .any(|capture| capture.session_id == session_id && capture.identity == identity)
    }

    /// The settled last turn whose checkpoint capture is still queued or in
    /// flight.
    pub(super) fn pending_checkpoint_turn(&self, session_id: Uuid) -> Option<Uuid> {
        if !self.session_captures_git_checkpoints(session_id) {
            return None;
        }
        self.state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.turns.last())
            .filter(|turn| turn.status != TurnStatus::Running)
            .filter(|turn| self.checkpoint_capture_pending(session_id, turn.turn_count))
            .map(|turn| turn.id)
    }

    pub(super) fn ending_checkpoint_pending(&self, session_id: Uuid) -> bool {
        self.pending_checkpoint_turn(session_id).is_some()
    }

    /// The pending checkpoint turn the transcript surfaces — only once a
    /// client-owned queue entry is actually waiting on the capture (the
    /// hidden continue nudge counts; daemon-owned prompts answer to the
    /// daemon's own drain). A capture that blocks nothing stays silent: the
    /// "Checking for changes…" card explains why a send has not started, it
    /// is not a progress report for background work.
    pub(super) fn blocked_checkpoint_turn(&self, session_id: Uuid) -> Option<Uuid> {
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)?;
        if session
            .queued_messages
            .iter()
            .all(|message| message.is_agent_owned())
        {
            return None;
        }
        self.pending_checkpoint_turn(session_id)
    }

    pub(super) fn defer_queue_drain(&mut self, session_id: Uuid) {
        if !self.pending_queue_drains.contains(&session_id) {
            self.pending_queue_drains.push(session_id);
        }
    }

    /// Queues the newest finished turn's checkpoint for capture.
    ///
    /// Bookkeeping only. The capture itself is upwards of ten `git`
    /// invocations, one of them a `git add -A` over the whole worktree, and the
    /// hottest caller is the driver-event drain that shares the UI thread with
    /// rendering — so the work belongs to
    /// [`Self::start_pending_checkpoint_captures`], which every caller that
    /// holds a `Context` runs straight after queueing.
    pub(super) fn capture_latest_turn_checkpoint_for(&mut self, session_id: Uuid) {
        if !self.session_captures_git_checkpoints(session_id) {
            return;
        }
        let Some((session, turn)) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| {
                session
                    .turns
                    .last()
                    .filter(|turn| turn.status != TurnStatus::Running)
                    .map(|turn| (session, turn))
            })
        else {
            return;
        };
        let turn_count = turn.turn_count;
        // Read-only planning turns have nothing for Git to capture.
        if turn.status == TurnStatus::Interrupted
            && interrupted_planning_turn_has_no_file_changes(
                session,
                turn.id,
                !self.stale_task_details.contains(&session_id),
            )
        {
            return;
        }
        if self.checkpoint_capture_pending(session_id, turn_count) {
            return;
        }
        let Some(project_path) = self
            .workspace_path_for_session(session)
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        self.pending_checkpoint_captures
            .push(PendingCheckpointCapture {
                session_id,
                identity: waku_protocol::TurnCheckpointIdentity {
                    turn_id: turn.id,
                    history_generation: session.history_generation,
                },
                turn_count,
                project_path,
                untouched: session.detail_loaded
                    && !self.stale_task_details.contains(&session_id)
                    && turn.status == TurnStatus::Interrupted
                    && !session.transcript_blocks.iter().any(|block| {
                        block.turn_id == Some(turn.id)
                            && block.activities.iter().any(|activity| {
                                !activity.file_changes.is_empty()
                                    || matches!(
                                        activity.kind,
                                        ActivityKind::Command
                                            | ActivityKind::FileChange
                                            | ActivityKind::Tool
                                    )
                            })
                    }),
            });
    }

    /// Runs queued turn checkpoints on the background executor.
    ///
    /// A capture lands a frame or many later, and the turn it belongs to may be
    /// gone by then, so the result is matched by turn UUID and history
    /// generation. Only a queued send waits on it: the transcript's rewind
    /// affordance appears when `invalidate_checkpoint_refs` prompts the next
    /// prefetch to notice the new ref.
    pub(super) fn start_pending_checkpoint_captures(&mut self, cx: &mut Context<Self>) {
        for request in std::mem::take(&mut self.pending_checkpoint_captures) {
            let PendingCheckpointCapture {
                session_id,
                identity,
                turn_count,
                project_path,
                untouched,
            } = request;
            if !self.session_captures_git_checkpoints(session_id) {
                continue;
            }
            let Some(workspace) = self.workspace_client_for_session(session_id) else {
                continue;
            };
            if !self
                .checkpoint_captures_in_flight
                .insert((session_id, identity))
            {
                continue;
            }
            cx.spawn(async move |waku, cx| {
                let captured = cx
                    .background_executor()
                    .spawn({
                        let project_path = project_path.clone();
                        async move {
                            match workspace.request(
                                waku_client::WorkspaceOperation::CaptureTurn {
                                    cwd: project_path,
                                    session_id,
                                    turn_count,
                                    untouched,
                                    identity: Some(identity),
                                },
                            )? {
                                waku_client::WorkspaceResult::Checkpoint { checkpoint } => {
                                    Ok(checkpoint)
                                }
                                _ => anyhow::bail!(
                                    "the daemon returned an invalid checkpoint response"
                                ),
                            }
                        }
                    })
                    .await;
                waku.update(cx, |waku, cx| {
                    waku.checkpoint_captures_in_flight
                        .remove(&(session_id, identity));
                    if waku
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .and_then(|session| {
                            waku_protocol::TurnCheckpointIdentity::for_turn(session, turn_count)
                        })
                        != Some(identity)
                    {
                        // An old result must not attach even an Error card to a reused turn.
                        waku.drain_pending_workspace_cleanups(cx);
                        cx.notify();
                        return;
                    }
                    let selected = waku.state.selected_session == Some(session_id);
                    if selected {
                        waku.sync_transcript_rows();
                    }
                    let previous_kinds = if selected {
                        waku.transcript_row_kinds.borrow().clone()
                    } else {
                        Vec::new()
                    };
                    let checkpoint = match captured {
                        Ok(checkpoint) => checkpoint,
                        Err(error) => {
                            waku.show_toast(tr!("errors.capture_turn_checkpoint", error = error));
                            Checkpoint {
                                turn_count,
                                git_ref: checkpoint::checkpoint_ref(session_id, turn_count),
                                status: CheckpointStatus::Error,
                                files: Vec::new(),
                                additions: 0,
                                deletions: 0,
                                created_at: unix_time(),
                            }
                        }
                    };
                    waku.invalidate_checkpoint_refs();
                    let mut attached_turn_id = None;
                    if let Some(session) = waku.state.session_mut(session_id)
                        && let Some(turn) = session
                            .turns
                            .iter_mut()
                            .find(|turn| turn.id == identity.turn_id)
                    {
                        turn.checkpoint = Some(checkpoint);
                        attached_turn_id = Some(turn.id);
                    }
                    if let Some(turn_id) = attached_turn_id
                        && selected
                    {
                        // Reconcile a standalone card by row identity, then
                        // remeasure the terminal response when the card is
                        // hosted inline before its footer.
                        waku.splice_transcript_rows_after_visibility_change(&previous_kinds);
                        waku.remeasure_changed_files(turn_id);
                    }
                    if waku.composer_session_id() == Some(session_id) {
                        waku.refresh_turn_land_suggestion(cx);
                    }
                    let resume_queue = waku.pending_queue_drains.contains(&session_id);
                    if resume_queue {
                        waku.pending_queue_drains.retain(|id| *id != session_id);
                        waku.drain_queued_message(session_id, cx);
                    }
                    // The landed capture may be the ending checkpoint an
                    // archived worktree cleanup was waiting on.
                    waku.drain_pending_workspace_cleanups(cx);
                    cx.notify();
                    if attached_turn_id.is_some() {
                        // Let the new transcript row paint before SQLite work.
                        // Without this save, a checkpoint that lands after the
                        // turn's final stream save can disappear on relaunch.
                        cx.spawn(async move |waku, cx| {
                            cx.background_executor().timer(STREAM_FRAME_INTERVAL).await;
                            let _ = waku.update(cx, |waku, _| waku.save());
                        })
                        .detach();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    pub(super) fn fork_session_from_response(
        &mut self,
        session_id: Uuid,
        turn_count: usize,
        cx: &mut Context<Self>,
    ) {
        if self.response_fork_preparations.contains_key(&session_id)
            || self.submission_preparations.contains(&session_id)
        {
            self.show_toast(tr!("session.response_cannot_fork"));
            cx.notify();
            return;
        }
        let Some(source) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            self.show_toast(tr!("session.response_unavailable"));
            cx.notify();
            return;
        };
        // Forking an offline remote session is use — start its interactive
        // connect. This fork still fails below; the user retries once the
        // daemon lands.
        if let waku_client::DaemonKey::Remote(host) = self.daemons.session_owner(session_id)
            && self.daemons.daemon_for_session(session_id).is_none()
        {
            self.use_remote_host(host, cx);
        }
        if self.state.selected_session != Some(session_id)
            || !matches!(source.status, SessionStatus::Idle | SessionStatus::Failed)
            || !source.provider.supports_conversation_fork()
            || source
                .turns
                .get(turn_count.saturating_sub(1))
                .is_none_or(|turn| turn.turn_count != turn_count || !turn.provider_turn_started)
        {
            self.show_toast(tr!("session.response_cannot_fork"));
            cx.notify();
            return;
        }
        let Some(source_workspace_path) = self
            .workspace_path_for_session(&source)
            .map(std::path::Path::to_path_buf)
        else {
            self.show_toast(tr!("errors.task_project_not_found"));
            cx.notify();
            return;
        };

        let provider = source.provider;
        let project_id = source.project_id;
        let fork_title = next_response_fork_title(
            source.display_title(),
            self.state
                .sessions
                .iter()
                .filter(|session| session.project_id == project_id)
                .map(AgentSession::display_title),
        );
        let provider_turn_count = source
            .turns
            .iter()
            .take(turn_count)
            .filter(|turn| turn.provider_turn_started)
            .count();
        let turns_to_remove = source.provider_turns_after(turn_count);
        let driver = self
            .runtimes
            .get(&session_id)
            .map(|runtime| runtime.driver.clone());
        let binary_provider = match provider {
            ProviderKind::Amp => Some("Amp"),
            ProviderKind::Copilot => Some("GitHub Copilot"),
            ProviderKind::Muse => Some("Muse Code"),
            ProviderKind::OpenCode => Some("OpenCode"),
            ProviderKind::Grok => Some("Grok Build"),
            _ => None,
        };
        let binary =
            binary_provider.and_then(|_| self.provider_binary_for_session(session_id, provider));
        if let Some(provider_name) = binary_provider
            && binary.is_none()
        {
            self.show_toast(tr!(
                "errors.provider_not_installed",
                provider = provider_name
            ));
            cx.notify();
            return;
        }
        let driver_start = if matches!(
            provider,
            ProviderKind::Codex | ProviderKind::DeepSeek | ProviderKind::OhMyPi | ProviderKind::Pi
        ) && driver.is_none()
        {
            match self.driver_start_request_for_session(&source, source_workspace_path.clone()) {
                Ok(request) => Some(request),
                Err(error) => {
                    self.show_toast(tr!("errors.fork_task", error = error));
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let Some(workspace_client) = self.workspace_client_for_session(source.id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let request = ResponseForkRequest {
            workspace_client,
            source,
            source_workspace_path,
            fork_title,
            turn_count,
            provider_turn_count,
            turns_to_remove,
            binary,
            driver,
            driver_start,
        };

        self.response_fork_preparations
            .insert(session_id, turn_count);
        self.hide_toast();
        cx.notify();

        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { perform_response_fork(request) })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_response_fork(session_id, turn_count, provider, result, cx);
            });
        })
        .detach();
    }

    fn finish_response_fork(
        &mut self,
        session_id: Uuid,
        turn_count: usize,
        provider: ProviderKind,
        result: Result<PreparedResponseFork, String>,
        cx: &mut Context<Self>,
    ) {
        if self.response_fork_preparations.get(&session_id) != Some(&turn_count) {
            return;
        }
        self.response_fork_preparations.remove(&session_id);

        let PreparedResponseFork {
            forked,
            prepared_driver,
            checkpoint_warning,
        } = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                if matches!(provider, ProviderKind::Pi | ProviderKind::OhMyPi) {
                    // A failed restore after one of these creates a fork can
                    // leave the resident RPC process on that fork. Recreate it
                    // lazily from the source cursor on its next prompt.
                    if let Some(runtime) = self.runtimes.remove(&session_id) {
                        runtime.driver.close();
                    }
                }
                self.drain_queued_message(session_id, cx);
                self.show_toast(error);
                cx.notify();
                return;
            }
        };

        if let Some(prepared) = prepared_driver
            && !self.runtimes.contains_key(&session_id)
        {
            self.install_prepared_driver(session_id, prepared);
        }
        self.invalidate_checkpoint_refs();

        let fork_id = forked.id;
        self.daemons
            .claim_session(fork_id, self.daemons.session_owner(session_id));
        self.state.push_session(forked);
        self.analytics
            .track(crate::analytics::Event::ResponseForked {
                provider: provider.id(),
                turn_number: turn_count,
            });
        self.select_session(fork_id, cx);
        self.drain_queued_message(session_id, cx);
        match checkpoint_warning {
            Some(error) => {
                self.show_toast(tr!("session.forked_with_checkpoint_warning", error = error))
            }
            None => self.show_success_toast(tr!("session.forked_from_response")),
        }
        cx.notify();
    }

    /// Composer Enter clears the field after emitting its event. A response
    /// fork temporarily owns the source provider, so restore a keyboard
    /// submission on the next task turn instead of racing it against the fork.
    pub(super) fn defer_restore_composer_after_fork(
        &self,
        session_id: Uuid,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let composer = self.composer.clone();
        cx.spawn(async move |waku, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if waku.state.selected_session == Some(session_id) {
                    composer.update(cx, |input, cx| {
                        if input.content(cx).is_empty() {
                            input.set_content(prompt, cx);
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn begin_message_edit(
        &mut self,
        action: UserMessageAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let UserMessageAction {
            session_id,
            message_id,
            turn_count,
        } = action;
        let Some((message_index, initial_message, attachments)) = self
            .state
            .sessions
            .iter()
            .find(|session| {
                session.id == session_id
                    && session.provider.supports_conversation_rollback()
                    && matches!(session.status, SessionStatus::Idle | SessionStatus::Failed)
            })
            .and_then(|session| {
                let turn = session
                    .turns
                    .iter()
                    .find(|turn| turn.turn_count == turn_count)?;
                session
                    .messages
                    .iter()
                    .enumerate()
                    .find_map(|(index, message)| {
                        (message.id == message_id
                            && message.turn_id == Some(turn.id)
                            && message.role == MessageRole::User)
                            .then(|| {
                                (
                                    index,
                                    // Editing pulls each atom's payload back
                                    // inline — the same text a sent draft
                                    // carries, never the chip markup.
                                    composer::atom_payload_content(
                                        message.visible_content(),
                                        &message.atoms,
                                    ),
                                    message.attachments.clone(),
                                )
                            })
                    })
            })
        else {
            self.show_toast(tr!("session.message_not_editable"));
            cx.notify();
            return;
        };

        let input = cx.new(|cx| ComposerInput::new(window, cx).padding_x(px(12.0), cx));
        input.update(cx, |input, cx| input.set_content(initial_message, cx));
        cx.subscribe(
            &input,
            |this: &mut Self, _, event: &ComposerEvent, cx| match event {
                ComposerEvent::Submit(prompt) => {
                    this.submit_message_edit_prompt(prompt.clone(), cx)
                }
                // An edited past message resubmits from that point; there is
                // no running turn for it to steer.
                ComposerEvent::SubmitSteer(prompt) => {
                    this.submit_message_edit_prompt(prompt.clone(), cx)
                }
                ComposerEvent::Edited => cx.notify(),
                ComposerEvent::Focus => {}
                ComposerEvent::BackspaceOnEmpty
                | ComposerEvent::InlineAtomClicked(_)
                | ComposerEvent::InlineAtomActivated(_) => {}
            },
        )
        .detach();
        self.message_edit = Some(MessageEdit {
            session_id,
            message_id,
            turn_count,
            input: input.clone(),
            attachments,
        });
        self.hide_toast();
        self.remeasure_transcript_message(message_index);
        let focus_handle = input.read(cx).focus();
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    pub(super) fn cancel_message_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .message_edit
            .as_ref()
            .is_some_and(|edit| self.submission_preparations.contains(&edit.session_id))
        {
            return;
        }
        let Some(edit) = self.message_edit.take() else {
            return;
        };
        let message_index = self.selected_session().and_then(|session| {
            session
                .messages
                .iter()
                .position(|message| message.id == edit.message_id)
        });
        if let Some(message_index) = message_index {
            self.remeasure_transcript_message(message_index);
        }
        let focus_handle = self.composer_focus(cx);
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    pub(super) fn submit_message_edit(&mut self, cx: &mut Context<Self>) {
        let prompt = self
            .message_edit
            .as_ref()
            .map(|edit| edit.input.read(cx).content(cx).to_owned())
            .unwrap_or_default();
        self.submit_message_edit_prompt(prompt, cx);
    }

    fn submit_message_edit_prompt(&mut self, prompt: String, cx: &mut Context<Self>) {
        let Some(edit) = self.message_edit.clone() else {
            return;
        };
        if self.submission_preparations.contains(&edit.session_id) {
            return;
        }
        // Keyboard submission clears ComposerInput after emitting its event.
        // Use the event's captured value rather than rereading the field; the
        // button path enters here with its own pre-clear content as well.
        let prompt = prompt.trim().to_owned();
        if prompt.is_empty() && edit.attachments.is_empty() {
            self.show_toast(tr!("session.edited_message_empty"));
            cx.notify();
            return;
        }
        let provider_prompt = composer::merged_submission(&prompt, &edit.attachments)
            .expect("edited text or retained attachments always form a submission");
        let display_content = (!edit.attachments.is_empty()).then_some(prompt);
        self.start_message_rewind(
            edit.clone(),
            ComposerSubmission {
                boss_reply: None,
                configuration: None,
                prompt: provider_prompt,
                display_content,
                human_content: None,
                attachments: edit.attachments,
                // The edit input held payloads, not chips — the rewritten
                // message carries no atom spans.
                message_atoms: Vec::new(),
                atoms: Vec::new(),
                annotations: Vec::new(),
                queued_id: None,
                from_durable_queue: false,
                hidden: false,
            },
            cx,
        );
    }

    fn start_message_rewind(
        &mut self,
        edit: MessageEdit,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        let session_id = edit.session_id;
        let turn_count = edit.turn_count;
        let retained_turn_count = turn_count.saturating_sub(1);
        let Some(source) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| {
                session
                    .turns
                    .iter()
                    .any(|turn| turn.turn_count == turn_count)
            })
        else {
            self.show_toast(tr!("session.message_unavailable"));
            cx.notify();
            return;
        };
        if self.state.selected_session != Some(session_id) {
            self.show_toast(tr!("session.select_before_rewind"));
            cx.notify();
            return;
        }
        if !matches!(source.status, SessionStatus::Idle | SessionStatus::Failed) {
            self.show_toast(tr!("session.stop_before_rewind"));
            cx.notify();
            return;
        }
        let rollback_turns = source.provider_turns_after(retained_turn_count);
        if !source.provider.supports_conversation_rollback()
            || (rollback_turns > 0 && source.provider_cursor.is_none())
        {
            self.show_toast(tr!(
                "session.provider_cannot_rewind",
                provider = source.provider.display_name()
            ));
            cx.notify();
            return;
        }
        let Some(project_path) = self
            .workspace_path_for_session(&source)
            .map(std::path::Path::to_path_buf)
        else {
            self.show_toast(tr!("errors.task_project_not_found"));
            cx.notify();
            return;
        };
        let provider_turn_count = source
            .turns
            .iter()
            .take(retained_turn_count)
            .filter(|turn| turn.provider_turn_started)
            .count();
        let provider_resume_at = retained_turn_count
            .checked_sub(1)
            .and_then(|index| source.turns.get(index))
            .and_then(|turn| turn.provider_resume_at.clone());
        let driver = self
            .runtimes
            .get(&session_id)
            .map(|runtime| runtime.driver.clone());
        let needs_binary = rollback_turns > 0
            && (matches!(source.provider, ProviderKind::Amp)
                || (source.provider == ProviderKind::Copilot && retained_turn_count > 0)
                || (source.provider == ProviderKind::OpenCode && driver.is_none())
                || (source.provider == ProviderKind::Muse && driver.is_none())
                || (source.provider == ProviderKind::Grok && retained_turn_count > 0));
        let binary = needs_binary
            .then(|| self.provider_binary_for_session(session_id, source.provider))
            .flatten();
        if needs_binary && binary.is_none() {
            self.show_toast(tr!(
                "errors.provider_not_found",
                provider = source.provider.display_name()
            ));
            cx.notify();
            return;
        }
        let driver_start = if rollback_turns > 0
            && matches!(
                source.provider,
                ProviderKind::Codex
                    | ProviderKind::DeepSeek
                    | ProviderKind::OhMyPi
                    | ProviderKind::Pi
            )
            && driver.is_none()
        {
            match self.driver_start_request_for_session(&source, project_path.clone()) {
                Ok(request) => Some(request),
                Err(error) => {
                    self.show_toast(error.to_string());
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let previous_status = source.status;
        let previous_turn_count = source.turns.len();
        let provider = source.provider;
        let provider_cursor = source.provider_cursor.clone();
        let session_title = source.display_title().to_owned();
        let cursor_source = (provider == ProviderKind::Cursor).then(|| source.clone());
        let edited_message_id = edit.message_id;
        let Some(edited_message_index) = source
            .turns
            .iter()
            .find(|turn| turn.turn_count == turn_count)
            .and_then(|turn| {
                source.messages.iter().position(|message| {
                    message.id == edited_message_id
                        && message.turn_id == Some(turn.id)
                        && message.role == MessageRole::User
                })
            })
        else {
            self.show_toast(tr!("session.message_unavailable"));
            cx.notify();
            return;
        };
        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let request = MessageRewindRequest {
            workspace_client,
            session_id,
            provider,
            provider_cursor,
            session_title,
            cursor_source,
            previous_turn_count,
            project_path,
            retained_turn_count,
            rollback_turns,
            provider_turn_count,
            provider_resume_at,
            binary,
            driver,
            driver_start,
        };

        // A rewind is two journal moves: the workspace restore, then the
        // resubmitted prompt — in that order, so a pending "revert"
        // prediction resolves before the send closes the window.
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::GitRevert,
        );
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::PromptSend {
                canned: action_predictions::canned_prompt_id(
                    &submission.prompt,
                    &self.state.suggested_prompts,
                ),
            },
        );

        // Optimistically leave edit mode and show the replacement bubble at
        // accept time. The main composer switches to its non-cancellable
        // spinner while every Git, process, native transcript, and provider
        // operation runs off the UI thread. Failure restores both the original
        // bubble and this edit input.
        let original_message = self.state.session_mut(session_id).and_then(|session| {
            let message = session
                .messages
                .iter_mut()
                .find(|message| message.id == edited_message_id)?;
            let original = message.clone();
            message.content = submission.prompt.clone();
            message.display_content = submission.display_content.clone();
            message.attachments = submission.attachments.clone();
            message.atoms = submission.message_atoms.clone();
            session.status = SessionStatus::Connecting;
            session.updated_at = unix_time();
            Some(original)
        });
        let Some(original_message) = original_message else {
            self.show_toast(tr!("session.message_unavailable"));
            cx.notify();
            return;
        };
        self.message_edit = None;
        self.submission_preparations.insert(session_id);
        self.hide_toast();
        self.remeasure_transcript_message(edited_message_index);
        cx.notify();

        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { perform_message_rewind(request) })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_message_rewind(
                    edit,
                    submission,
                    edited_message_id,
                    original_message,
                    previous_status,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    fn finish_message_rewind(
        &mut self,
        edit: MessageEdit,
        submission: ComposerSubmission,
        edited_message_id: Uuid,
        original_message: Message,
        previous_status: SessionStatus,
        result: Result<PreparedMessageRewind, String>,
        cx: &mut Context<Self>,
    ) {
        let session_id = edit.session_id;
        let turn_count = edit.turn_count;
        if !self.submission_preparations.remove(&session_id) {
            return;
        }
        self.submission_stages.remove(&session_id);
        self.drain_pending_workspace_cleanups(cx);
        let selected = self.state.selected_session == Some(session_id);
        let prepared = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                if let Some(session) = self.state.session_mut(session_id) {
                    if let Some(message) = session
                        .messages
                        .iter_mut()
                        .find(|message| message.id == edited_message_id)
                    {
                        *message = original_message;
                    }
                    if session.status == SessionStatus::Connecting {
                        session.status = previous_status;
                    }
                }
                if selected && self.message_edit.is_none() {
                    self.message_edit = Some(edit.clone());
                }
                if selected
                    && let Some(message_index) = self.selected_session().and_then(|session| {
                        session
                            .messages
                            .iter()
                            .position(|message| message.id == edited_message_id)
                    })
                {
                    self.remeasure_transcript_message(message_index);
                }
                self.show_toast(error);
                cx.notify();
                return;
            }
        };
        let PreparedMessageRewind {
            provider_rewind_cursor,
            claude_fork,
            mut prepared_driver,
            reset_native_session,
            cleanup_error,
        } = prepared;
        let retained_turn_count = turn_count.saturating_sub(1);
        let provider_and_removed_turns = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| {
                (
                    session.provider,
                    session.turns.len().saturating_sub(retained_turn_count),
                )
            });
        let Some((provider, removed_turns)) = provider_and_removed_turns else {
            return;
        };
        if selected {
            self.sync_transcript_rows();
        }
        let previous_kinds = if selected {
            self.transcript_row_kinds.borrow().clone()
        } else {
            Vec::new()
        };
        if let Some(session) = self.state.session_mut(session_id) {
            if let Some(fork) = &claude_fork {
                for turn in session.turns.iter_mut().take(retained_turn_count) {
                    if let Some(remapped) = turn
                        .provider_resume_at
                        .as_ref()
                        .and_then(|message_id| fork.message_ids.get(message_id))
                        .cloned()
                    {
                        turn.provider_resume_at = Some(remapped);
                    }
                }
                session.provider_cursor = Some(fork.cursor.clone());
            } else if reset_native_session {
                session.provider_cursor = None;
            } else if let Some(cursor) = provider_rewind_cursor.clone() {
                session.provider_cursor = Some(cursor);
            }
            session.truncate_after_turn(retained_turn_count);
            session.status = SessionStatus::Idle;
        }

        if let Some(prepared) = prepared_driver.as_mut() {
            // Startup announces the source cursor before a cold driver-backed
            // rollback finishes. It is stale now; do not let it overwrite the
            // rewound cursor after this driver is installed.
            while prepared.events.try_recv().is_ok() {}
        }
        if let Some(prepared) = prepared_driver {
            self.install_prepared_driver(session_id, prepared);
        }
        if claude_fork.is_some()
            || reset_native_session
            || (matches!(
                provider,
                ProviderKind::Amp
                    | ProviderKind::Cursor
                    | ProviderKind::DeepSeek
                    | ProviderKind::OpenCode
                    | ProviderKind::Grok
            ) && provider_rewind_cursor.is_some())
        {
            // Headless drivers retain their original native session ID. Recreate
            // them lazily so the next prompt resumes the fork instead.
            if let Some(runtime) = self.runtimes.remove(&session_id) {
                runtime.driver.close();
            }
            self.mark_background_work_lost(session_id);
        } else if let Some(runtime) = self.runtimes.get_mut(&session_id) {
            runtime
                .pending_events
                .retain(|event| matches!(event, DriverEvent::BackgroundWork(_)));
            runtime.stream_remeasure_pending = false;
            runtime.stream_phase = None;
            runtime.pending_permission = None;
            runtime.pending_user_input = None;
            runtime.pending_computer_approval = None;
        }
        self.invalidate_checkpoint_refs();
        if self
            .message_edit
            .as_ref()
            .is_some_and(|current| current.session_id == session_id)
        {
            self.message_edit = None;
        }
        if selected {
            self.activities_expanded.clear();
            self.expanded_activity_items.clear();
            self.expanded_turns.clear();
            self.expanded_trigger_groups.clear();
            self.expanded_changed_files.clear();
            self.changed_files_diff_hover = None;
            self.changed_files_diffs.clear();
            self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
            self.transcript_control_focuses.borrow_mut().clear();
            self.splice_transcript_rows_after_visibility_change(&previous_kinds);
            self.show_toast(match cleanup_error {
                None => tr!("session.rewound", turn = turn_count),
                Some(error) => tr!(
                    "session.rewound_with_stale_refs",
                    turn = turn_count,
                    error = error
                ),
            });
        }
        self.analytics
            .track(crate::analytics::Event::ConversationRolledBack {
                provider: provider.id(),
                turns: removed_turns,
            });
        cx.notify();
        self.submit_submission_for_session(session_id, submission, cx);
    }

    /// Resolves the turn options a driver should run with, dropping a reasoning
    /// effort or service tier the resolved model does not offer. Driver start
    /// and in-session option changes both go through this so they cannot
    /// disagree about what the session is currently set to.
    pub(super) fn session_options(&self, session: &AgentSession) -> SessionOptions {
        let key = self.daemons.session_owner(session.id);
        let model = session.model.clone().or_else(|| {
            self.provider_probe_on(key, session.provider)
                .and_then(ProviderProbe::preferred_model)
                .map(|model| model.id.clone())
        });
        let model_metadata = self.model_metadata_for_session(session);
        let mut reasoning_effort = session.reasoning_effort.clone().filter(|effort| {
            model_metadata.is_some_and(|model| {
                model
                    .reasoning_efforts
                    .iter()
                    .any(|option| option.id == *effort)
            })
        });
        let mut service_tier = session.service_tier.clone().filter(|tier| {
            tier == "default"
                || model_metadata.is_some_and(|model| {
                    model.service_tiers.iter().any(|option| option.id == *tier)
                })
        });
        let context_window = session.context_window.clone().filter(|window| {
            model_metadata.is_some_and(|model| {
                model
                    .context_windows
                    .iter()
                    .any(|option| option.id == *window)
            })
        });
        if let Some(requested) = model.as_deref()
            && let Some(probe) = self.provider_probe_on(key, session.provider)
            && let Some(matched) = waku_protocol::model_catalog::packed_catalog_model(
                &probe.models,
                requested,
                session.provider,
            )
        {
            if reasoning_effort.is_none() {
                reasoning_effort = waku_protocol::model_catalog::packed_suffix_reasoning_effort(
                    &matched.suffix,
                    &matched.model.reasoning_efforts,
                );
            }
            if service_tier.is_none() {
                service_tier = waku_protocol::model_catalog::packed_suffix_service_tier(
                    &matched.suffix,
                    &matched.model.service_tiers,
                );
            }
        }
        SessionOptions {
            mode: session.runtime_mode,
            model,
            reasoning_effort,
            service_tier,
            context_window,
        }
    }

    fn prompt_configuration(&self, session: &AgentSession) -> waku_client::PromptConfiguration {
        let mut options = self.session_options(session);
        if session.reasoning_effort.is_some() {
            options
                .reasoning_effort
                .clone_from(&session.reasoning_effort);
        }
        if session.service_tier.is_some() {
            options.service_tier.clone_from(&session.service_tier);
        }
        if session.context_window.is_some() {
            options.context_window.clone_from(&session.context_window);
        }
        waku_client::PromptConfiguration {
            provider: session.provider,
            options,
        }
    }

    pub(super) fn record_model_configuration(&mut self, session_id: Uuid, automatic: bool) {
        use waku_protocol::task_metadata::ConfigurationChange as Change;
        if let Some(session) = self.state.sessions.iter().find(|s| s.id == session_id) {
            self.record_configuration_changes(
                session_id,
                vec![
                    Change::model(session),
                    Change::Effort(session.reasoning_effort.clone()),
                    Change::Tier(session.service_tier.clone()),
                    Change::Context(session.context_window.clone()),
                ],
                automatic.then_some(session.metadata_revision),
            );
        }
    }

    fn capture_submission_configuration(
        &self,
        session_id: Uuid,
        submission: &mut ComposerSubmission,
    ) {
        if submission.configuration.is_none()
            && let Some(session) = self.state.sessions.iter().find(|s| s.id == session_id)
            && !routing::pending_auto_route(session)
        {
            submission.configuration = Some(self.prompt_configuration(session));
        }
    }

    pub(super) fn agent_preset_for_session(&self, session: &AgentSession) -> Option<String> {
        if session.provider != ProviderKind::DeepSeek {
            return None;
        }
        session.agent_preset.clone().or_else(|| {
            self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)
                .and_then(ProviderProbe::preferred_agent_preset)
                .map(|preset| preset.id.clone())
        })
    }

    pub(super) fn agent_preset_label_for_session(&self, session: &AgentSession) -> Option<String> {
        let id = self.agent_preset_for_session(session)?;
        Some(
            self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)
                .and_then(|probe| probe.agent_presets.iter().find(|preset| preset.id == id))
                .map(|preset| preset.display_name())
                .unwrap_or(id),
        )
    }

    /// Releases provider processes for sessions nobody has touched in a while.
    ///
    /// Codex, Pi and Oh My Pi keep a process resident between turns, so an abandoned task
    /// otherwise holds an agent — and, with Computer Use on, a whole process
    /// tree — for as long as the app runs. Recreating a runtime is exactly the
    /// work the next prompt already does after Stop, and the resume cursor is
    /// persisted, so the conversation survives.
    pub(super) fn reap_idle_sessions(&mut self) {
        if self.last_idle_session_sweep.elapsed() < IDLE_SESSION_SWEEP_INTERVAL {
            return;
        }
        self.last_idle_session_sweep = Instant::now();
        let idle = self
            .runtimes
            .iter()
            .filter(|(session_id, runtime)| {
                let session = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == **session_id);
                session_is_reapable(
                    session,
                    runtime.last_active_at.elapsed(),
                    self.session_has_live_background_work(**session_id),
                )
            })
            .map(|(session_id, _)| *session_id)
            .collect::<Vec<_>>();
        for session_id in idle {
            // Idle reaping is an explicit daemon-runtime release. Merely
            // dropping a client attachment must not stop work observed by a
            // second desktop or browser client.
            if let Some(runtime) = self.runtimes.remove(&session_id) {
                runtime.driver.close();
            }
        }
        self.reap_idle_agy_terminals();
        self.trim_resident_transcripts();
    }

    /// Applies a changed model, effort, tier, or mode to a session. Transports
    /// that carry these per turn absorb the change and keep running; the rest
    /// are torn down so the next prompt starts with the new options.
    pub(super) fn apply_session_options(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let resume = self.pending_rush_resume(session_id);
        self.apply_session_options_with_rush_resume(session_id, resume, cx);
    }

    /// Rush resumes only after the provider has received the new tier.
    pub(super) fn apply_session_options_with_rush_resume(
        &mut self,
        session_id: Uuid,
        resume: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let Some(options) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| self.session_options(session))
        else {
            return;
        };
        let Some(runtime) = self.runtimes.get_mut(&session_id) else {
            if let Some(resume) = resume
                && self.take_rush_resume(session_id, resume)
            {
                self.resume_rushed_session(session_id, cx);
            }
            return;
        };
        runtime.options_generation = Uuid::new_v4();
        let generation = runtime.options_generation;
        runtime.options_deferred = true;
        if runtime.options_in_flight.is_some()
            || self
                .state
                .sessions
                .iter()
                .any(|s| s.id == session_id && s.status.is_busy())
        {
            return;
        }
        runtime.options_in_flight = Some(generation);
        runtime.options_deferred = false;
        let driver = runtime.driver.clone();
        cx.spawn(async move |waku, cx| {
            let applied = cx
                .background_executor()
                .spawn(async move { driver.apply_options(options) })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                let Some(runtime) = waku
                    .runtimes
                    .get_mut(&session_id)
                    .filter(|runtime| runtime.options_in_flight == Some(generation))
                else {
                    return;
                };
                runtime.options_in_flight = None;
                if runtime.options_generation != generation {
                    let resume = waku.pending_rush_resume(session_id);
                    waku.apply_session_options_with_rush_resume(session_id, resume, cx);
                    return;
                }
                if !applied {
                    waku.reset_session_runtime(session_id);
                    cx.notify();
                }
                if let Some(resume) = resume
                    && waku.take_rush_resume(session_id, resume)
                {
                    waku.resume_rushed_session(session_id, cx);
                }
                waku.drain_queued_message(session_id, cx);
            });
        })
        .detach();
    }

    /// The CLI path that launches `provider` on the daemon owning
    /// `session_id`. A remote host's own probe answers first — an installed
    /// probe's path is already valid on that machine, and a completed probe
    /// that found nothing closes the provider. While a host has never been
    /// probed the fallback stays optimistic: its own override, else the bare
    /// command name resolved against the remote PATH. `None` means a probe
    /// that ran found no install.
    pub(super) fn provider_binary_for_session(
        &self,
        session_id: Uuid,
        provider: ProviderKind,
    ) -> Option<PathBuf> {
        match self.daemons.session_owner(session_id) {
            waku_client::DaemonKey::Remote(_) => {
                let key = self.daemons.session_owner(session_id);
                match self.provider_probe_on(key, provider) {
                    Some(probe) => probe.installed.then(|| {
                        probe
                            .path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from(provider.command()))
                    }),
                    None => Some(
                        self.provider_overrides_for_key(key)
                            .get(&provider)
                            .cloned()
                            .map(PathBuf::from)
                            .unwrap_or_else(|| PathBuf::from(provider.command())),
                    ),
                }
            }
            waku_client::DaemonKey::Local => self
                .provider_probe_on(waku_client::DaemonKey::Local, provider)
                .and_then(|probe| probe.path.clone()),
        }
    }

    pub(super) fn driver_start_request_for_session(
        &self,
        session: &AgentSession,
        cwd: PathBuf,
    ) -> anyhow::Result<DriverStartRequest> {
        let key = self.daemons.session_owner(session.id);
        let daemon = self
            .daemons
            .daemon_for_session(session.id)
            .ok_or_else(|| anyhow::anyhow!("the task's daemon is not connected"))?;
        // A resolved probe answers now; an unanswered one — detection still
        // in flight after a restart, or a CLI not yet installed — defers to
        // `start_driver`, which waits on the daemon's own probe rather than
        // failing the submission outright.
        let binary = match self.provider_binary_for_session(session.id, session.provider) {
            Some(path) => ProviderBinary::Resolved(path),
            None => ProviderBinary::Probe {
                binary_override: self
                    .provider_overrides_for_key(key)
                    .get(&session.provider)
                    .cloned(),
            },
        };
        let agent_preset = self.agent_preset_for_session(session);
        let SessionOptions {
            mode,
            model,
            reasoning_effort,
            service_tier,
            context_window,
        } = self.session_options(&session);
        Ok(DriverStartRequest {
            session_id: session.id,
            provider: session.provider,
            binary,
            options: DriverStartOptions {
                // Filled by `start_driver` once `binary` resolves.
                binary: PathBuf::new(),
                cwd,
                mode,
                model,
                reasoning_effort,
                service_tier,
                context_window,
                agent_preset,
                computer_use_enabled: self.state.computer_use_enabled
                    && self.state.computer_use_experiment_enabled,
                read_own_transcript: session.side_chat_of.is_some()
                    || !session.suspended_provider_sessions.is_empty()
                    || session.pending_provider_context.is_some(),
                provider_cursor: session.provider_cursor.clone(),
            },
            event_wake: self.event_wake_tx.clone(),
            daemon,
        })
    }

    /// Flush operations accepted before the runtime existed. Called after
    /// any runtime install so controls land on the thread that was started
    /// for them, including when a submission starts it.
    pub(super) fn drain_pending_runtime_operations(&mut self, session_id: Uuid) {
        let Some(operations) = self.pending_runtime_operations.remove(&session_id) else {
            return;
        };
        if let Some(runtime) = self.runtimes.get(&session_id) {
            for operation in operations {
                match operation {
                    runtime::PendingRuntimeOperation::Goal(operation) => {
                        runtime.driver.goal(operation)
                    }
                    runtime::PendingRuntimeOperation::Compact => {
                        if self
                            .state
                            .sessions
                            .iter()
                            .any(|session| session.id == session_id && !session.is_busy())
                        {
                            runtime.driver.compact();
                        }
                    }
                }
            }
        }
    }

    /// Start the session's provider runtime for a thread control, without a
    /// prompt or a turn. Goals live on the provider thread itself, so this
    /// mirrors the Codex CLI, whose thread starts at launch: prepare the
    /// workspace, spawn the provider, and let the queued controls
    /// drain once the runtime installs. The session stays `Idle` throughout —
    /// no turn begins and nothing lands in the transcript.
    pub(super) fn start_control_runtime(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if self.runtimes.contains_key(&session_id)
            || self.control_runtime_starts.contains(&session_id)
            || self.submission_preparations.contains(&session_id)
        {
            // An installed or installing runtime picks the queue up when the
            // install path drains pending controls.
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            self.pending_runtime_operations.remove(&session_id);
            return;
        };
        let project_id = session.project_id;
        let workspace = session.workspace.clone();
        let allow_worktree_creation = !session.has_started();
        let next_turn_count = session.turns.last().map_or(1, |turn| turn.turn_count + 1);
        let provisional_cwd = self
            .workspace_path_for_session(session)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let driver_start = self.driver_start_request_for_session(session, provisional_cwd);
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .or_else(|| self.boss_ui.projects.get(&project_id))
            .cloned()
        else {
            self.pending_runtime_operations.remove(&session_id);
            self.show_toast(tr!("errors.prepare_task_project_not_found"));
            cx.notify();
            return;
        };
        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            self.pending_runtime_operations.remove(&session_id);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        self.control_runtime_starts.insert(session_id);
        cx.notify();
        let sync_default_branch = self.state.new_worktree_sync_default_branch;
        let sync_branches = self.state.new_worktree_sync_branches.clone();
        let capture_checkpoints = self.session_captures_git_checkpoints(session_id);
        let checkpoint_generation = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map_or(0, |session| session.history_generation);
        cx.spawn(async move |waku, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    prepare_submission(
                        workspace_client,
                        project,
                        workspace,
                        allow_worktree_creation,
                        Some(routing::SessionStartPlan::Direct(driver_start)),
                        None,
                        None,
                        session_id,
                        next_turn_count,
                        checkpoint_generation,
                        sync_default_branch,
                        sync_branches,
                        capture_checkpoints,
                        None,
                    )
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_control_runtime_start(session_id, prepared, cx);
            });
        })
        .detach();
    }

    fn finish_control_runtime_start(
        &mut self,
        session_id: Uuid,
        prepared: anyhow::Result<PreparedSubmission>,
        cx: &mut Context<Self>,
    ) {
        if !self.control_runtime_starts.remove(&session_id) {
            return;
        }
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // The control is lost but nothing else is: messages queued
                // behind this start resubmit through the ordinary path,
                // which starts its own runtime.
                self.pending_runtime_operations.remove(&session_id);
                self.unwind_unconfirmed_pursuit_turn(session_id);
                if error.downcast_ref::<WorkspaceRecoveryRequired>().is_some() {
                    self.show_workspace_recovery_notice(session_id);
                } else {
                    self.show_toast(error.to_string());
                    self.drain_queued_message(session_id, cx);
                }
                cx.notify();
                return;
            }
        };
        let PreparedSubmission {
            workspace,
            checkpoint_warning: _,
            lfs_warning: _,
            worktree_restored,
            driver,
            started_route: _,
            turn_route: _,
        } = prepared;
        if !self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id)
        {
            // The task was removed while its provider was starting.
            self.pending_runtime_operations.remove(&session_id);
            if let Some(Ok(prepared)) = driver {
                prepared.handle.close();
            }
            return;
        }
        let workspace_changed = self.state.session_mut(session_id).is_some_and(|session| {
            let changed = session.workspace != workspace;
            session.workspace = workspace;
            changed
        });
        let selected = self.state.selected_session == Some(session_id);
        if (workspace_changed || worktree_restored) && selected {
            self.invalidate_workspace_queries(cx);
            self.reload_clean_right_panel_file_editors(cx);
            self.ensure_right_panel_terminals(cx);
        }
        if worktree_restored && selected {
            self.show_toast(tr!("session.worktree_recreated"));
        }
        match driver {
            Some(Ok(prepared)) => {
                if self.runtimes.contains_key(&session_id) {
                    // Another path installed a runtime meanwhile; that thread
                    // is the session's, so the control routes there instead.
                    prepared.handle.close();
                    self.drain_pending_runtime_operations(session_id);
                } else {
                    // Install drains the pending operations itself.
                    self.install_prepared_driver(session_id, prepared);
                }
            }
            None => self.drain_pending_runtime_operations(session_id),
            Some(Err(error)) => {
                self.pending_runtime_operations.remove(&session_id);
                self.unwind_unconfirmed_pursuit_turn(session_id);
                self.show_toast(error.to_string());
                self.drain_queued_message(session_id, cx);
                cx.notify();
                return;
            }
        }
        self.save();
        self.drain_queued_message(session_id, cx);
        cx.notify();
    }

    fn install_prepared_driver(
        &mut self,
        session_id: Uuid,
        prepared: PreparedDriver,
    ) -> DriverHandle {
        // A fresh driver is not mid-drain of a cancelled turn; clear any
        // entry the replaced runtime left behind.
        self.cancel_drains.remove(&session_id);
        // The attached runtime's replayed and live events write onto the
        // session in place: its stored detail must land while the row is
        // still a skeleton, or everything the stream rebuilds stays
        // unpersistable and the next hydration discards it. A row already
        // hydrated by a racing load keeps its newer copy.
        if let Some(mut window) = prepared.transcript_window
            && let Some(existing) = self.state.session_mut(session_id)
            && !existing.detail_loaded
        {
            if let Some(header) = window.session_header.take() {
                *existing = *header;
            }
            let view = transcript_window::materialize_session(existing, &window);
            self.transcript_views.insert(session_id, view);
        }
        let handle = prepared.handle.clone();
        self.runtimes.insert(
            session_id,
            SessionRuntime {
                driver: prepared.handle,
                options_generation: Uuid::nil(),
                options_in_flight: None,
                options_deferred: false,
                events: prepared.events,
                pending_events: VecDeque::new(),
                pending_steers: VecDeque::new(),
                stream_phase: None,
                detail_visible: None,
                pending_reasoning_newlines: 0,
                stream_remeasure_pending: false,
                pending_permission: None,
                pending_daemon_request: None,
                pending_user_input: None,
                pending_computer_approval: None,
                computer_use_previews: Vec::new(),
                computer_session_grants: HashSet::new(),
                last_driver_error: None,
                last_active_at: Instant::now(),
                last_background_refresh_at: Instant::now()
                    .checked_sub(BACKGROUND_WORK_REFRESH_INTERVAL)
                    .unwrap_or_else(Instant::now),
                sandbox_setup: None,
            },
        );
        // Startup can emit before the background task hands this receiver to
        // the runtime map. Wake once after installation so those buffered
        // events cannot be stranded behind an already-consumed edge.
        signal_event_pump(&self.event_wake_tx);
        // Controls accepted while no runtime existed ride the first
        // install, whichever path performed it. The driver applies them once
        // its thread opens, before any queued prompt.
        self.drain_pending_runtime_operations(session_id);
        handle
    }

    /// The composer's Continue affordance with no typed prompt. A stopped
    /// turn gets the hidden nudge — [`CONTINUE_PROMPT`] reaches the provider
    /// but no transcript row, title, or restored draft comes of it — while a
    /// quarantined transfer session that hasn't run yet gets the hand-off:
    /// the sender's note plus where the files landed.
    pub(super) fn continue_interrupted_session(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.composer_session() else {
            return;
        };
        if self.model_picker_has_no_providers() {
            return;
        }
        if let Some(submission) = self.quarantine_handoff_submission(session) {
            let session_id = session.id;
            if self.big_picture.is_open() {
                self.submit_composer_submission_to(session_id, submission, cx);
            } else {
                self.submit_composer_submission(submission, cx);
            }
            return;
        }
        let session_id = session.id;
        let Some(submission) = self.interrupted_session_continue_submission(session_id, cx) else {
            return;
        };
        if self.big_picture.is_open() {
            self.submit_composer_submission_to(session_id, submission, cx);
        } else {
            self.submit_composer_submission(submission, cx);
        }
    }

    /// `continue_interrupted_session` for an explicit session — a side
    /// chat composer's play button reaches its stopped turn without
    /// passing through the selection.
    pub(super) fn continue_interrupted_session_to(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(submission) = self.interrupted_session_continue_submission(session_id, cx) else {
            return;
        };
        self.submit_composer_submission_to(session_id, submission, cx);
    }

    /// The submission a Continue sends on `session_id`: the dead turn's
    /// own prompt when it never reached the provider, else the hidden
    /// continue. Idle Counsel receives a review request.
    fn interrupted_session_continue_submission(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) -> Option<ComposerSubmission> {
        if self.model_picker_has_no_providers() {
            return None;
        }
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)?;
        let interrupted = self.session_awaits_continue(session);
        let counsel = self.counsel_can_continue(session);
        if !interrupted && !counsel {
            return None;
        }
        let resend = interrupted
            .then(|| composer::undelivered_turn_resend(session))
            .flatten();
        let stopped = Self::latest_turn_was_user_stopped(session);
        if stopped
            && resend.is_none()
            && let Some(message) = session.queued_messages.iter().find(|message| {
                !message.is_agent_owned() && message.hidden && message.content == CONTINUE_PROMPT
            })
        {
            self.stopped_queue_sends
                .entry(session_id)
                .or_default()
                .insert(message.id);
            self.drain_queued_message(session_id, cx);
            return None;
        }
        // Follow-ups after other kinds of interruption can resume on their
        // own. A manual Stop holds them until a subsequent turn finishes.
        let nudge_covered = !stopped
            && session
                .queued_messages
                .iter()
                .any(|message| !message.is_agent_owned());
        Some(match resend {
            Some((turn_id, message_id, mut submission)) => {
                // A page cannot replace daemon history. Keep the saved tail
                // for CheckSubmission, even when it is the only turn. Removing
                // it would turn the retry into an unvalidated draft send.
                let paged = self.transcript_views.contains_key(&session_id);
                if paged && self.runtime_submission_checks.contains_key(&session_id) {
                    return None;
                }
                if let Some(sets) = self.sent_annotations.get_mut(&session_id) {
                    if let Some(position) = sets.iter().position(|(id, _)| *id == message_id) {
                        submission.annotations = sets[position].1.as_ref().clone();
                        if !paged {
                            sets.remove(position);
                        }
                    }
                }
                if !paged && let Some(session) = self.state.session_mut(session_id) {
                    session.unwind_unstarted_turn(turn_id);
                }
                submission
            }
            None if nudge_covered => return None,
            None if counsel && !interrupted => ComposerSubmission::hidden_prompt(
                waku_protocol::counsel::COUNSEL_REVIEW_PROMPT.to_owned(),
            ),
            None => ComposerSubmission::hidden_continue(),
        })
    }

    pub(super) fn submit_composer_submission(
        &mut self,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        // QA uses the session for its terminal and draft only. Never launch a provider here.
        if let Some(qa) = &self.qa_window {
            if !submission.hidden && self.qa_accepts_submission(qa.record.session_id) {
                self.qa_boss_message(submission, cx);
            }
            return;
        }
        // Visible employee prompts use the employee control channel.
        // Hidden reminders stay on the selected session's normal path.
        if !submission.hidden
            && let Some(command) = self.composer_boss_command()
        {
            if let Some(owner) = self.composer_voice_pad_owner() {
                self.retire_press_to_talk_bubble(owner, cx);
            }
            match self.composer_target(&command) {
                boss::ComposerTarget::Boss => {
                    self.submit_boss_composer_command(command, submission, false, cx);
                }
                target => {
                    self.submit_composer_employee_send(
                        command,
                        target,
                        submission,
                        waku_client::AgentPromptDelivery::Queue,
                        cx,
                    );
                }
            }
            return;
        }
        if let Some(session_id) = self
            .selected_session()
            .filter(|session| !self.session_detail_is_ready(session))
            .map(|session| session.id)
        {
            self.restore_composer_submission(session_id, submission, cx);
            self.ensure_session_loaded(session_id, cx);
            cx.notify();
            return;
        }
        let Some(session) = self.selected_session() else {
            return;
        };
        if self.response_fork_preparations.contains_key(&session.id) {
            return;
        }
        if !submission.hidden && let Some(key) = self.boss_submission_key_for(session) {
            let session_id = session.id;
            self.retire_press_to_talk_bubble(session_id, cx);
            self.submit_routed_boss_chat(key, session_id, submission, cx);
            return;
        }
        let session_id = session.id;
        let (is_background, is_busy) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| {
                (
                    session.status == SessionStatus::Background,
                    session.is_busy(),
                )
            })
            .unwrap_or_default();
        // A message leaving this composer retires the transcription
        // bubble anchored to its pad — hidden nudges keep it.
        if !submission.hidden
            && let Some(owner) = self.composer_voice_pad_owner()
        {
            self.retire_press_to_talk_bubble(owner, cx);
        }
        if !submission.hidden {
            self.note_user_message_target(session_id);
            self.record_action(
                Some(session_id),
                action_predictions::JournalAction::PromptSend {
                    canned: action_predictions::canned_prompt_id(
                        &submission.prompt,
                        &self.state.suggested_prompts,
                    ),
                },
            );
        }
        if is_background {
            // The turn is parked on detached work and the provider is idle,
            // so the message goes straight in as a steer: queued, it would
            // wait for a settle that only the message itself could hasten.
            self.steer_composer_submission(submission, cx);
            return;
        }
        if is_busy || self.provider_switch_in_flight.contains(&session_id) {
            // While the agent is working — or a provider switch is still
            // compacting — Enter queues a follow-up instead of refusing the
            // message. The queue drains once the turn settles.
            self.enqueue_follow_up_submission(session_id, submission, cx);
            return;
        }
        self.submit_submission_for_session(session_id, submission, cx);
    }

    /// `submit_composer_submission` for an explicit session, used by Big
    /// Picture's targeted composer where the destination is a card rather
    /// than whatever the workspace has selected.
    pub(super) fn submit_composer_submission_to(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        self.submit_composer_submission_to_with_canned(session_id, submission, None, false, cx);
    }

    pub(super) fn submit_canned_prompt_to(
        &mut self,
        session_id: Uuid,
        action_id: &'static str,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let employee = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| self.session_is_employee(session))
            .and_then(|_| {
                Some((
                    self.boss_ui.identities.get(&session_id)?.name.as_str(),
                    self.boss_ui.job_titles.get(&session_id)?.as_str(),
                ))
            });
        let prompt = action_predictions::include_employee_context(prompt, employee);
        self.submit_composer_submission_to_with_canned(
            session_id,
            ComposerSubmission::plain(prompt),
            Some(action_id),
            false,
            cx,
        );
    }

    pub(super) fn submit_composer_submission_to_with_canned(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        canned: Option<&'static str>,
        queue_background: bool,
        cx: &mut Context<Self>,
    ) {
        if self.qa_window.is_some() {
            self.restore_composer_submission(session_id, submission, cx);
            return;
        }
        if self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && !self.session_detail_is_ready(session))
        {
            self.restore_composer_submission(session_id, submission, cx);
            self.ensure_session_loaded(session_id, cx);
            cx.notify();
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            self.restore_composer_submission(session_id, submission, cx);
            return;
        };
        if self.response_fork_preparations.contains_key(&session.id) {
            self.restore_composer_submission(session_id, submission, cx);
            return;
        }
        // The session's pad bubble rides no further than a send — hidden
        // nudges are the app's own traffic, not the user's message.
        if !submission.hidden {
            self.retire_press_to_talk_bubble(session_id, cx);
        }
        if !submission.hidden {
            self.record_action(
                Some(session_id),
                action_predictions::JournalAction::PromptSend {
                    canned: canned.or_else(|| {
                        action_predictions::canned_prompt_id(
                            &submission.prompt,
                            &self.state.suggested_prompts,
                        )
                    }),
                },
            );
        }
        if !submission.hidden && let Some(key) = self.boss_submission_key_for(&session) {
            self.submit_routed_boss_chat(key, session.id, submission, cx);
            return;
        }
        if session.status == SessionStatus::Background && !queue_background {
            self.steer_session_submission(session.id, submission, cx);
            return;
        }
        if session.is_busy() || self.provider_switch_in_flight.contains(&session.id) {
            if !session.boss_managed
                && !self.provider_switch_in_flight.contains(&session.id)
                && self
                    .runtimes
                    .get(&session.id)
                    .and_then(|runtime| runtime.driver.daemon_runtime_id())
                    .is_some()
            {
                self.submit_submission_for_session(session.id, submission, cx);
            } else {
                self.enqueue_follow_up_submission(session.id, submission, cx);
            }
            return;
        }
        self.submit_submission_for_session(session.id, submission, cx);
    }

    /// Deliver a steer while the provider can consume it in the current turn.
    /// While the turn or its runtime is unavailable, defer to the next safe phase.
    pub(super) fn steer_composer_submission(
        &mut self,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        // A deliverable command must wait behind the boss's active turn,
        // even when the user invokes the composer's steer shortcut.
        if !submission.hidden && self.live_deliverable_page().is_some() {
            self.submit_composer_submission(submission, cx);
            return;
        }
        // The armed boss command's steer lands in the boss's live turn —
        // or queues behind it — the same retargeting a plain send takes.
        // A chip-picked employee gets it as an interrupt instead: steered
        // into an open turn, parked behind one when there is none.
        if !submission.hidden
            && let Some(command) = self.composer_boss_command()
        {
            match self.composer_target(&command) {
                boss::ComposerTarget::Boss => {
                    self.submit_boss_composer_command(command, submission, true, cx);
                }
                target => {
                    if let Some(owner) = self.composer_voice_pad_owner() {
                        self.retire_press_to_talk_bubble(owner, cx);
                    }
                    self.submit_composer_employee_send(
                        command,
                        target,
                        submission,
                        waku_client::AgentPromptDelivery::Interrupt,
                        cx,
                    );
                }
            }
            return;
        }
        let Some(session_id) = self.state.selected_session else {
            return;
        };
        if !submission.hidden
            && let Some(owner) = self.composer_voice_pad_owner()
        {
            self.retire_press_to_talk_bubble(owner, cx);
        }
        if !submission.hidden {
            self.note_user_message_target(session_id);
        }
        self.steer_session_submission(session_id, submission, cx);
    }

    /// [`Self::steer_composer_submission`] for an explicit session.
    pub(super) fn steer_session_submission(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        if !submission.hidden
            && let Some(key) = self.state.sessions.iter()
                .find(|session| session.id == session_id)
                .and_then(|session| self.boss_submission_key_for(session))
        {
            self.submit_routed_boss_chat(key, session_id, submission, cx);
            return;
        }
        if submission.boss_reply.is_some() {
            self.enqueue_follow_up_submission(session_id, submission, cx);
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            self.restore_composer_submission(session_id, submission, cx);
            return;
        };
        // A steer aimed at an expired employee has no live turn to fold
        // into — its record may still read busy while the roster already
        // settled it. Re-enter admission the same way a prompt does.
        if self.boss_ui.expired.contains(&session.id) {
            self.submit_expired_employee_submission(session.id, submission, cx);
            return;
        }
        if !session.is_busy() {
            self.submit_composer_submission_to(session.id, submission, cx);
            return;
        }
        // A live driver reports the outcome asynchronously via SteerAccepted
        // or SteerRejected once a steer is handed off.
        if !self.session_can_steer(&session) {
            if !submission.hidden && session.archived_at.is_none() {
                let queued_id = *submission.queued_id.get_or_insert_with(Uuid::new_v4);
                let deferred = self.deferred_steers.entry(session.id).or_default();
                if !deferred.iter().any(|steer| steer.queued_id == queued_id) {
                    deferred.push_back(DeferredSteer {
                        turn_id: session.active_turn_id(),
                        queued_id,
                    });
                }
            }
            self.enqueue_steer_follow_up_submission(session.id, submission, cx);
            if !self.runtimes.contains_key(&session.id) {
                self.start_runtime_attachment(session.id, cx);
            }
            return;
        }
        let workspace_path = self
            .workspace_path_for_session(&session)
            .map(Path::to_path_buf);
        let provider_prompt = self.expand_work_item_references(
            workspace_path.as_deref(),
            &self.resolve_skill_submission(
                session.provider,
                &submission.prompt,
                &self.submission_catalog(&session),
            ),
        );
        if submission.prompt != provider_prompt {
            if submission.display_content.is_none() {
                submission.display_content = Some(submission.prompt.clone());
            }
            submission.prompt = provider_prompt.clone();
        }
        // Keep every steer visible while the provider acknowledges it. The
        // queued identity also lets acceptance replace the preview in place
        // and rejection leave the same prompt available for the next turn.
        submission.queued_id.get_or_insert_with(Uuid::new_v4);
        let queued_message = submission.clone().into_queued_message();
        self.enqueue_steer_follow_up_submission(session.id, submission.clone(), cx);
        if let Some(runtime) = self.runtimes.get_mut(&session.id) {
            runtime
                .driver
                .steer_with_submission(provider_prompt, queued_message);
            runtime.pending_steers.push_back(submission);
        }
        cx.notify();
    }

    pub(super) fn session_can_steer(&self, session: &AgentSession) -> bool {
        session.archived_at.is_none()
            && !self.provider_switch_in_flight.contains(&session.id)
            && session_accepts_immediate_steer(session)
            && self
                .runtimes
                .get(&session.id)
                .is_some_and(|runtime| runtime.driver.supports_steer())
    }

    pub(super) fn session_can_request_steer(&self, session: &AgentSession) -> bool {
        session.is_busy()
            && session.archived_at.is_none()
            && self
                .runtimes
                .get(&session.id)
                .is_none_or(|runtime| runtime.driver.supports_steer())
    }

    pub(super) fn latest_turn_was_user_stopped(session: &AgentSession) -> bool {
        session.turns.last().is_some_and(|turn| {
            turn.status == TurnStatus::Interrupted
                && turn.interruption == Some(waku_protocol::model::TurnInterruption::You)
        })
    }

    fn retry_deferred_steers(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let Some(mut deferred) = self.deferred_steers.remove(&session_id) else {
            return;
        };
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let can_deliver = self.session_can_steer(session)
            && self.runtimes.get(&session_id).is_some_and(|runtime| {
                runtime.pending_events.is_empty() && runtime.events.is_empty()
            })
            && !deferred.iter().any(|steer| {
                self.pending_desktop_queue_removals
                    .contains(&steer.queued_id)
                    || self
                        .pending_desktop_queue_writes
                        .get(&session_id)
                        .is_some_and(|writes| {
                            writes.iter().any(|write| write.id == steer.queued_id)
                        })
            });
        let ready = take_ready_deferred_steers(session, &mut deferred, can_deliver);
        if !deferred.is_empty() {
            self.deferred_steers.insert(session_id, deferred);
        }
        for queued_id in ready {
            self.steer_queued_message(session_id, queued_id, cx);
        }
    }

    /// A composer send whose target chip names an employee rides the
    /// roster's control channel rather than the session launch path — the
    /// daemon folds it into a queued or dispatching launch envelope, parks
    /// it behind a live turn, steers it into one for the steer shortcut,
    /// and re-enters admission for an expired record. A stale pick — an
    /// employee that left the roster after being chosen — refuses closed
    /// instead of rerouting the draft to the boss chat it was not written
    /// for. On refusal the draft returns to the composer untouched.
    pub(super) fn submit_composer_employee_send(
        &mut self,
        command: boss::BossCommand,
        target: boss::ComposerTarget,
        mut submission: ComposerSubmission,
        delivery: waku_client::AgentPromptDelivery,
        cx: &mut Context<Self>,
    ) {
        let restore_session = match command.context {
            boss::BossCommandContext::Employee(id) => id,
            _ => self.state.selected_session.unwrap_or(command.session_id),
        };
        let session_id = match target {
            boss::ComposerTarget::Employee(session_id) => session_id,
            boss::ComposerTarget::Stale { name, .. } => {
                self.restore_composer_submission(restore_session, submission, cx);
                self.show_toast(tr!("boss.command_target_gone", name = name));
                cx.notify();
                return;
            }
            // Both callers only hand employee-targeted sends here.
            boss::ComposerTarget::Boss => return,
        };
        if let Some(reason) = self
            .employee_prompt_control(&command)
            .and_then(|control| control.reason)
        {
            self.restore_composer_submission(restore_session, submission, cx);
            self.show_toast(reason);
            cx.notify();
            return;
        }
        let interaction = matches!(command.context, boss::BossCommandContext::Employee(_));
        let prompt = if interaction {
            submission.prompt.clone()
        } else {
            submission.prompt.trim().to_owned()
        };
        if prompt.trim().is_empty() {
            // The daemon refuses an empty employee prompt — so does the
            // composer, quietly, keeping whatever else the draft staged.
            self.restore_composer_submission(restore_session, submission, cx);
            cx.notify();
            return;
        }
        let Some(client) = self
            .daemon_for_session(session_id)
            .map(|daemon| daemon.client())
        else {
            self.restore_composer_submission(restore_session, submission, cx);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        if !submission.hidden {
            self.record_action(
                Some(session_id),
                action_predictions::JournalAction::PromptSend {
                    canned: action_predictions::canned_prompt_id(
                        &submission.prompt,
                        &self.state.suggested_prompts,
                    ),
                },
            );
        }
        // A resumed employee's row reopens ahead of the dispatch — the
        // same early unarchive the expired-send path does.
        self.unarchive_session(session_id, false, cx);
        let was_expired = self.boss_ui.expired.contains(&session_id);
        let submission_id = interaction.then(|| {
            self.boss_ui
                .employee_composer_submission(session_id, &prompt, delivery)
        });
        let request = if let Some(submission_id) = submission_id {
            if (self.transcript_session_id() == Some(session_id)
                || (self.right_panel_visible
                    && self.active_right_panel_surface()
                        == Some(&RightPanelSurface::SideChat(session_id))))
                && !was_expired
                && self.selected_queued_employee().is_none()
                && self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .is_some_and(|session| {
                        !session.is_busy()
                            || ((delivery == waku_client::AgentPromptDelivery::Interrupt
                                || session.status == SessionStatus::Background)
                                && session.active_turn_id().is_some()
                                && self
                                    .runtimes
                                    .get(&session_id)
                                    .is_some_and(|runtime| runtime.driver.supports_steer()))
                    })
            {
                submission.queued_id = Some(submission_id);
                if let Some(preview) = submission.transcript_preview() {
                    self.show_employee_prompt_preview(session_id, preview, cx);
                }
            }
            waku_client::Command::EmployeeComposerPrompt {
                viewed_employee_id: session_id,
                submission_id,
                prompt,
                delivery,
            }
        } else {
            waku_client::Command::Boss {
                operation: waku_client::boss::BossOperation::Control {
                    session_id,
                    action: waku_client::boss::EmployeeControl::Prompt {
                        decision_summary: None,
                        prompt,
                        delivery: Some(delivery),
                    },
                },
            }
        };
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.request(session_id, Uuid::nil(), request) })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                match result {
                    Ok(_) => {
                        if let Some(id) = submission_id {
                            waku.boss_ui
                                .accept_employee_composer_submission(session_id, id);
                            if submission.queued_id == Some(id)
                                && waku.employee_prompt_previews.get(&session_id).is_some_and(
                                    |previews| previews.iter().any(|preview| preview.id == id),
                                )
                            {
                                waku.wait_for_employee_prompt_confirmation(
                                    session_id, id, submission, delivery, cx,
                                );
                            }
                        }
                        if was_expired && !interaction {
                            let name = waku
                                .boss_ui
                                .identities
                                .get(&session_id)
                                .map(|identity| identity.name.clone())
                                .unwrap_or_else(|| tr!("boss.trigger_employee"));
                            waku.show_success_toast(tr!(
                                "boss.employee_resume_queued",
                                name = name
                            ));
                        }
                    }
                    Err(error) => {
                        if let Some(id) = submission_id {
                            waku.take_employee_prompt_preview(session_id, id);
                            waku.refresh_runtime_submission_indicator(session_id, cx);
                            waku.boss_ui.restore_employee_composer_submission(
                                session_id,
                                id,
                                submission.prompt.clone(),
                                delivery,
                            );
                        }
                        waku.restore_composer_submission(restore_session, submission, cx);
                        waku.show_toast(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_employee_prompt_preview(
        &mut self,
        session_id: Uuid,
        preview: Message,
        cx: &mut Context<Self>,
    ) {
        let id = preview.id;
        let previews = self.employee_prompt_previews.entry(session_id).or_default();
        if previews.iter().any(|preview| preview.id == id) {
            return;
        }
        previews.push(preview);
        self.refresh_runtime_submission_indicator(session_id, cx);
    }

    fn wait_for_employee_prompt_confirmation(
        &self,
        session_id: Uuid,
        id: Uuid,
        submission: ComposerSubmission,
        delivery: waku_client::AgentPromptDelivery,
        cx: &mut Context<Self>,
    ) {
        let project_id = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.project_id);
        cx.spawn(async move |waku, cx| {
            cx.background_executor().timer(UNSTARTED_TURN_TIMEOUT).await;
            let _ = waku.update(cx, |waku, cx| {
                if waku.take_employee_prompt_preview(session_id, id).is_none() {
                    return;
                }
                if let Some(project_id) = project_id {
                    waku.boss_ui.restore_employee_composer_submission(
                        session_id,
                        id,
                        submission.prompt.clone(),
                        delivery,
                    );
                    waku.recover_runtime_submissions(
                        session_id,
                        project_id,
                        VecDeque::from([submission]),
                        cx,
                    );
                }
                if waku.transcript_session_id() == Some(session_id) {
                    waku.show_toast(tr!("transcript.employee_prompt_unconfirmed"));
                }
                waku.refresh_runtime_submission_indicator(session_id, cx);
            });
        })
        .detach();
    }

    pub(super) fn take_employee_prompt_preview(
        &mut self,
        session_id: Uuid,
        id: Uuid,
    ) -> Option<Message> {
        let previews = self.employee_prompt_previews.get_mut(&session_id)?;
        let index = previews.iter().position(|preview| preview.id == id)?;
        let preview = previews.remove(index);
        if previews.is_empty() {
            self.employee_prompt_previews.remove(&session_id);
        }
        Some(preview)
    }

    /// A prompt, steer, or nudge aimed at an expired employee takes the
    /// roster's re-entry path rather than a provider launch: the ticket
    /// re-enters admission and resumes the same transcript, workspace, and
    /// config once a slot frees. A hidden nudge rides `resume` so the
    /// ticket records the cause it answers; a typed message parks as the
    /// envelope's next prompt. A record that cannot resume — an adopted
    /// worktree, a reused name — refuses with its own reason: the draft
    /// returns to the composer and the toast carries the refusal.
    fn submit_expired_employee_submission(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        let Some(operation) = expired_employee_operation(session_id, &submission) else {
            return;
        };
        let Some(client) = self
            .daemon_for_session(session_id)
            .map(|daemon| daemon.client())
        else {
            self.restore_composer_submission(session_id, submission, cx);
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        // A resumed employee's row reopens: its archive flag clears ahead
        // of the dispatch so the sidebar lists it again once the roster
        // re-admits it, not a catalog round-trip later.
        self.unarchive_session(session_id, false, cx);
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss { operation },
                    )
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                match result {
                    Ok(_) => {
                        let name = waku
                            .boss_ui
                            .identities
                            .get(&session_id)
                            .map(|identity| identity.name.clone())
                            .or_else(|| {
                                waku.state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == session_id)
                                    .map(|session| session.title.clone())
                            })
                            .filter(|name| !name.is_empty())
                            .unwrap_or_else(|| tr!("boss.trigger_employee"));
                        waku.show_success_toast(tr!("boss.employee_resume_queued", name = name));
                    }
                    Err(error) => {
                        waku.restore_composer_submission(session_id, submission, cx);
                        waku.show_toast(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Resolve presentation-preserving composer syntax immediately before a
    /// prompt crosses into a provider transport.
    /// Provider syntax resolution at the transport seam, against the
    /// catalog the submitting composer actually drew from — a side chat's
    /// own index, the selected session's otherwise.
    pub(super) fn resolve_provider_submission(
        &self,
        provider: ProviderKind,
        prompt: &str,
        catalog: &[SlashCommand],
    ) -> String {
        crate::composer_complete::resolved_submission(provider, prompt, catalog)
            .unwrap_or_else(|| prompt.to_owned())
    }

    /// Resolve only provider-native skill syntax for a live steering message.
    fn resolve_skill_submission(
        &self,
        provider: ProviderKind,
        prompt: &str,
        catalog: &[SlashCommand],
    ) -> String {
        crate::composer_complete::resolved_skill_submission(provider, prompt, catalog)
            .unwrap_or_else(|| prompt.to_owned())
    }

    /// Rewrite the prompt's `#N` mentions as self-contained GitHub references
    /// for the provider. The composer and transcript keep the plain token;
    /// items the workspace's mention store never saw stay verbatim.
    fn expand_work_item_references(&self, workspace: Option<&Path>, prompt: &str) -> String {
        if !self.state.github.references_enabled || !prompt.contains('#') {
            return prompt.to_owned();
        }
        let Some(state) = workspace.and_then(|path| self.work_item_mentions.get(path)) else {
            return prompt.to_owned();
        };
        crate::composer_complete::expand_work_item_references(prompt, |number| {
            state.known.get(&number).cloned()
        })
    }

    pub(super) fn enqueue_follow_up_submission(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        self.park_follow_up_submission(session_id, submission, true, cx);
    }

    fn park_follow_up_submission(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        persist_follow_up: bool,
        cx: &mut Context<Self>,
    ) {
        self.capture_submission_configuration(session_id, &mut submission);
        submission.prompt = submission.prompt.trim().to_owned();
        if submission.prompt.is_empty() {
            return;
        }
        // The continue nudge stacks invisibly — one parked is already armed,
        // so a repeat press (or the restart-recovery path) adds no second.
        if submission.hidden
            && submission.prompt == CONTINUE_PROMPT
            && self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .is_some_and(|session| {
                    session
                        .queued_messages
                        .iter()
                        .any(composer::queued_message_is_continue)
                })
        {
            return;
        }
        // The annotation header already lives inside `prompt`; the structured
        // set parks under the queued id so the follow-up's replies can still
        // resolve its "Annotation N" citations once it sends.
        let annotations = std::mem::take(&mut submission.annotations);
        let mut message = submission.into_queued_message();
        if !annotations.is_empty() {
            self.queued_annotations.insert(message.id, annotations);
        }
        if persist_follow_up
            && !message.durable
            && !message.hidden
            && self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && session.has_started()
                    && !session.incognito
                    && !session.boss_managed
                    && !self.session_is_boss_owned(session)
            })
            && let Some(daemon) = self.daemon_for_session(session_id)
        {
            message.durable = true;
            let writes = self
                .pending_desktop_queue_writes
                .entry(session_id)
                .or_default();
            writes.push_back(message);
            if writes.len() == 1 {
                self.persist_next_desktop_follow_up(session_id, daemon, cx);
            }
            cx.notify();
            return;
        }
        let restore_position = persist_follow_up && message.durable;
        self.append_queued_follow_up(
            session_id,
            message,
            restore_position,
            !persist_follow_up,
        );
        self.save();
        cx.notify();
    }

    fn append_queued_follow_up(
        &mut self,
        session_id: Uuid,
        message: QueuedMessage,
        restore_position: bool,
        show_steer_preview: bool,
    ) {
        if let Some(session) = self.state.session_mut(session_id) {
            // A user's follow-up outranks an automatic goal reminder: pull
            // the parked reminder and let the next resting settle re-decide
            // whether the goal still needs one.
            if !message.hidden {
                session
                    .queued_messages
                    .retain(|queued| !goal_dialog::queued_message_is_managed_goal(queued));
            }
            if !message.durable
                || (!session
                    .queued_messages
                    .iter()
                    .any(|queued| queued.id == message.id)
                    && !session.messages.iter().any(|sent| sent.id == message.id))
            {
                if show_steer_preview {
                    append_queued_steer_preview(session, &message);
                }
                if restore_position {
                    // The head was removed to attempt delivery, but another
                    // turn or attachment won the race. It is still first.
                    session.queued_messages.insert(0, message);
                } else {
                    session.queued_messages.push(message);
                }
            }
            session.updated_at = unix_time();
        }
    }

    fn persist_next_desktop_follow_up(
        &mut self,
        session_id: Uuid,
        daemon: waku_client::DaemonSupervisor,
        cx: &mut Context<Self>,
    ) {
        let message = self.pending_desktop_queue_writes[&session_id]
            .front()
            .expect("queue write is pending")
            .clone();
        let client = daemon.client();
        let request = client.begin_request(
            session_id,
            Uuid::nil(),
            desktop_queue_command(message.id, Some(message)),
        );
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let response = request?.wait()?;
                    anyhow::ensure!(
                        matches!(response, waku_client::ResponsePayload::Ack),
                        "invalid queue acknowledgement"
                    );
                    Ok::<_, anyhow::Error>(())
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                let writes = waku
                    .pending_desktop_queue_writes
                    .get_mut(&session_id)
                    .expect("queue write is pending");
                let message = writes.pop_front().expect("queue write is pending");
                let has_more = !writes.is_empty();
                if !has_more {
                    waku.pending_desktop_queue_writes.remove(&session_id);
                }
                let message_id = message.id;
                let edit = waku.pending_desktop_queue_edits.remove(&message_id);
                match result {
                    Ok(()) => {
                        waku.append_queued_follow_up(session_id, message, false, false);
                        if edit {
                            waku.request_desktop_queue_removal(session_id, message_id, true, cx);
                        }
                    }
                    Err(error) => {
                        let project_id = waku
                            .state
                            .sessions
                            .iter()
                            .find(|session| session.id == session_id)
                            .map(|session| session.project_id);
                        if let Some(project_id) = project_id {
                            let annotations = waku
                                .queued_annotations
                                .remove(&message.id)
                                .unwrap_or_default();
                            let mut submission = ComposerSubmission::from_queued_message(message);
                            submission.from_durable_queue = false;
                            submission.annotations = annotations;
                            waku.recover_runtime_submissions(
                                session_id,
                                project_id,
                                VecDeque::from([submission]),
                                cx,
                            );
                        }
                        waku.show_toast(format!(
                            "Could not confirm the follow-up was queued: {error}"
                        ));
                    }
                }
                if has_more {
                    waku.persist_next_desktop_follow_up(session_id, daemon, cx);
                } else {
                    waku.drain_queued_message(session_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn enqueue_steer_follow_up_submission(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        self.park_follow_up_submission(session_id, submission, false, cx);
    }

    pub(super) fn remove_queued_message(
        &mut self,
        session_id: Uuid,
        message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        // A daemon-owned chip is cancelled at the source: the daemon drops
        // the parked prompt and the `queuedMessagesChanged` echo removes the
        // row here. Mutating locally would only hide a prompt that still
        // delivers.
        let message = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| {
                session
                    .queued_messages
                    .iter()
                    .find(|message| message.id == message_id)
            })
            .cloned();
        if message.as_ref().is_some_and(QueuedMessage::is_agent_owned) {
            self.cancel_queued_agent_prompt(session_id, message_id, cx);
            return;
        }
        if message.is_some_and(|message| message.durable) {
            self.request_desktop_queue_removal(session_id, message_id, false, cx);
            return;
        }
        if let Some(session) = self.state.session_mut(session_id) {
            session
                .queued_messages
                .retain(|message| message.id != message_id);
            session.messages.retain(|message| message.id != message_id);
        }
        self.queued_annotations.remove(&message_id);
        self.drain_pending_status_marker_turns(session_id, cx);
        self.drain_pending_action_prediction_turns(session_id, cx);
        self.save();
        cx.notify();
    }

    /// Ask the daemon to drop a parked agent prompt; the session's
    /// `queuedMessagesChanged` event removes the chip on success.
    fn cancel_queued_agent_prompt(
        &mut self,
        session_id: Uuid,
        queued_message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let client = self.daemon.client();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        session_id,
                        Uuid::nil(),
                        waku_client::Command::CancelQueuedPrompt { queued_message_id },
                    )
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, _cx| {
                    this.show_toast(tr!(
                        "composer.remove_followup_failed",
                        error = error.to_string()
                    ));
                });
            }
        })
        .detach();
    }

    /// Pop a queued message back into the composer so the user can edit and
    /// resubmit it.
    pub(super) fn edit_queued_message(
        &mut self,
        session_id: Uuid,
        message_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_desktop_queue_edits.contains(&message_id)
            || self.pending_desktop_queue_removals.contains(&message_id)
        {
            return;
        }
        let pending = self
            .pending_desktop_queue_writes
            .get(&session_id)
            .and_then(|writes| writes.iter().find(|message| message.id == message_id));
        let Some(message) = pending.or_else(|| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)?
                .queued_messages
                .iter()
                .find(|message| message.id == message_id)
        }) else {
            return;
        };
        if message.is_agent_owned() {
            return;
        }
        let durable = message.durable;
        let writing = pending.is_some();
        // Park only the draft present at click time. Text typed while waiting
        // for the daemon must stay in the composer.
        if durable
            && self.composer_draft_key()
                == Some(crate::persistence::ComposerDraftKey::Session(session_id))
            && !self.composer_is_empty(cx)
        {
            self.create_saved_draft(window, cx);
            if !self.composer_is_empty(cx) {
                return;
            }
        }
        if writing {
            // Removing before the write is acknowledged can leave a live
            // follow-up behind. The write callback removes it before draining.
            self.pending_desktop_queue_edits.insert(message_id);
            self.focus_queued_message_composer(session_id, window, cx);
            return;
        }
        if durable {
            self.request_desktop_queue_removal(session_id, message_id, true, cx);
            self.focus_queued_message_composer(session_id, window, cx);
            return;
        }
        let Some(message) = self.state.session_mut(session_id).and_then(|session| {
            let index = session
                .queued_messages
                .iter()
                .position(|message| message.id == message_id)?;
            let message = session.queued_messages.remove(index);
            session.messages.retain(|stored| stored.id != message_id);
            Some(message)
        }) else {
            return;
        };
        let mut submission = ComposerSubmission::from_queued_message(message);
        submission.annotations = self
            .queued_annotations
            .remove(&message_id)
            .unwrap_or_default();
        self.restore_composer_submission(session_id, submission, cx);
        self.focus_queued_message_composer(session_id, window, cx);
        self.drain_pending_status_marker_turns(session_id, cx);
        self.drain_pending_action_prediction_turns(session_id, cx);
        self.save();
        cx.notify();
    }

    fn focus_queued_message_composer(
        &self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The restored draft lands in the composer the message was queued
        // from — a side chat's lane when one holds the session's composer.
        let focus_handle = self
            .side_chat_composers
            .get(&session_id)
            .map(|chat| chat.composer.read(cx).focus())
            .unwrap_or_else(|| self.composer_focus(cx));
        window.focus(&focus_handle, cx);
    }

    fn request_desktop_queue_removal(
        &mut self,
        session_id: Uuid,
        message_id: Uuid,
        edit: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = self.daemon_for_session(session_id) else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            return;
        };
        if !self.pending_desktop_queue_removals.insert(message_id) {
            return;
        }
        let editing = edit
            .then(|| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .and_then(|session| {
                        session
                            .queued_messages
                            .iter()
                            .find(|message| message.id == message_id)
                            .map(|message| (session.project_id, message.clone()))
                    })
            })
            .flatten();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    daemon.client().request(
                        session_id,
                        Uuid::nil(),
                        desktop_queue_command(message_id, None),
                    )
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.pending_desktop_queue_removals.remove(&message_id);
                match result {
                    Ok(waku_client::ResponsePayload::Ack) => {
                        if let Some(session) = waku.state.session_mut(session_id) {
                            session
                                .queued_messages
                                .retain(|message| message.id != message_id);
                            session.messages.retain(|message| message.id != message_id);
                        }
                        let annotations = waku
                            .queued_annotations
                            .remove(&message_id)
                            .unwrap_or_default();
                        waku.paused_desktop_queue_sends.remove(&message_id);
                        if let Some((project_id, message)) = editing {
                            let mut submission = ComposerSubmission::from_queued_message(message);
                            submission.queued_id = None;
                            submission.from_durable_queue = false;
                            submission.annotations = annotations;
                            if waku
                                .side_chat_composers
                                .get(&session_id)
                                .is_some_and(|chat| {
                                    chat.composer.read(cx).content(cx).is_empty()
                                        && chat.atoms.is_empty()
                                        && chat.attachments.is_empty()
                                })
                            {
                                waku.restore_composer_submission(session_id, submission, cx);
                            } else {
                                let drafts = waku.state.saved_drafts.len();
                                waku.recover_runtime_submissions(
                                    session_id,
                                    project_id,
                                    VecDeque::from([submission]),
                                    cx,
                                );
                                if waku.state.saved_drafts.len() > drafts {
                                    waku.show_success_toast(tr!("drafts.saved_toast"));
                                }
                            }
                        }
                    }
                    result => {
                        let error = result
                            .err()
                            .map(|error| error.to_string())
                            .unwrap_or_else(|| "invalid queue acknowledgement".into());
                        waku.show_toast(tr!("composer.remove_followup_failed", error = error));
                    }
                }
                waku.drain_queued_message(session_id, cx);
                waku.drain_pending_status_marker_turns(session_id, cx);
                waku.drain_pending_action_prediction_turns(session_id, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Deliver a queued follow-up into the running turn right away instead of
    /// waiting for the turn to settle. Falls through the same paths as a
    /// composer steer: an idle session starts a fresh turn, an unsteerable
    /// one re-queues the message.
    pub(super) fn steer_queued_message(
        &mut self,
        session_id: Uuid,
        message_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.pending_desktop_queue_removals.contains(&message_id)
            || self
                .pending_desktop_queue_writes
                .get(&session_id)
                .is_some_and(|writes| writes.iter().any(|write| write.id == message_id))
        {
            return;
        }
        self.paused_desktop_queue_sends.remove(&message_id);
        if self.state.sessions.iter().any(|session| {
            session.id == session_id
                && !session.is_busy()
                && Self::latest_turn_was_user_stopped(session)
                && session
                    .queued_messages
                    .iter()
                    .any(|message| message.id == message_id && !message.is_agent_owned())
        }) {
            self.stopped_queue_sends
                .entry(session_id)
                .or_default()
                .insert(message_id);
            self.drain_queued_message(session_id, cx);
            return;
        }
        let Some(message) = self.state.session_mut(session_id).and_then(|session| {
            let index = session
                .queued_messages
                .iter()
                .position(|message| message.id == message_id)?;
            if session.queued_messages[index].is_agent_owned() {
                return None;
            }
            Some(session.queued_messages.remove(index))
        }) else {
            return;
        };
        if let Some(session) = self.state.session_mut(session_id) {
            session.messages.retain(|stored| stored.id != message_id);
        }
        let mut submission = ComposerSubmission::from_queued_message(message);
        submission.annotations = self
            .queued_annotations
            .remove(&message_id)
            .unwrap_or_default();
        self.save();
        self.steer_session_submission(session_id, submission, cx);
    }

    /// Activate the same action as the oldest queued row's Steer control,
    /// including while the active turn is temporarily unable to receive it.
    pub(super) fn steer_oldest_queued_message(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, message_id)) = self.composer_session().and_then(|session| {
            if !self.session_can_request_steer(session) {
                return None;
            }
            // A hidden queue entry is provider-facing text, not a follow-up
            // the user can steer — its own drain still delivers it. Same for
            // a daemon-owned agent prompt: its delivery is the daemon's. A
            // parked steer is not a queue row either — its preview trails
            // the transcript until the turn's drain delivers it.
            let message = session.queued_messages.iter().find(|message| {
                !message.hidden
                    && !message.is_agent_owned()
                    && !queued_message_is_pending_steer(session, message)
            })?;
            Some((session.id, message.id))
        }) else {
            return;
        };
        self.steer_queued_message(session_id, message_id, cx);
    }

    /// Start the next eligible follow-up once the session and runtime are ready.
    pub(super) fn drain_queued_message(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        self.retry_deferred_steers(session_id, cx);
        if self.response_fork_preparations.contains_key(&session_id)
            || self.provider_switch_in_flight.contains(&session_id)
            || self.pending_desktop_queue_writes.contains_key(&session_id)
            || self.runtime_submission_checks.contains_key(&session_id)
        {
            return;
        }
        if self
            .runtimes
            .get(&session_id)
            .is_some_and(|runtime| runtime.options_deferred)
            && self
                .state
                .sessions
                .iter()
                .any(|s| s.id == session_id && !s.status.is_busy())
        {
            self.apply_session_options(session_id, cx);
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            // Keep the drain armed until the catalog row arrives.
            self.defer_queue_drain(session_id);
            return;
        };
        // Queued prompts arrive with session detail. Hydration retries the drain.
        if !self.session_detail_is_ready(session) {
            self.ensure_session_loaded(session_id, cx);
            self.defer_queue_drain(session_id);
            return;
        }
        if self.ready_runtime_resume(session_id).is_some() {
            if self.ending_checkpoint_pending(session_id)
                || self.runtime_attach_pending.contains(&session_id)
            {
                self.defer_queue_drain(session_id);
                return;
            }
            self.submit_submission_for_session(
                session_id,
                ComposerSubmission::hidden_continue(),
                cx,
            );
            return;
        }
        if session.archived_at.is_some()
            || session.is_busy()
            || session.queued_messages.is_empty()
            || self.ending_checkpoint_pending(session_id)
            // Messages parked behind a control-initiated provider start stay
            // queued until that runtime installs.
            || self.control_runtime_starts.contains(&session_id)
            || self.runtime_attach_pending.contains(&session_id)
            || self.runtimes.get(&session_id).is_some_and(|runtime| runtime.options_in_flight.is_some())
            // Messages submitted while the session moved into a worktree
            // wait for the rebind, then start in the new directory.
            || self.worktree_move_pending.contains(&session_id)
            // Messages queued behind a cancelled turn's wire drain wait for
            // the provider's settle to free the driver first.
            || self.session_is_draining_cancel(session_id)
        {
            if self.runtime_attach_pending.contains(&session_id)
                || (self.ending_checkpoint_pending(session_id)
                    && (self.stopped_queue_sends.contains_key(&session_id)
                        || session
                            .queued_messages
                            .iter()
                            .any(|message| message.durable)))
            {
                self.defer_queue_drain(session_id);
            }
            return;
        }
        // Daemon-owned entries drain on the daemon's schedule, not this
        // client's — a mirrored agent prompt submitted here would double-
        // deliver once the daemon's own drain fires.
        let stopped = Self::latest_turn_was_user_stopped(session);
        let requested = self.stopped_queue_sends.remove(&session_id);
        let pending_removals = &self.pending_desktop_queue_removals;
        let paused = &self.paused_desktop_queue_sends;
        let Some(message) = self.state.session_mut(session_id).and_then(|session| {
            let explicitly_requested = requested.as_ref().and_then(|ids| {
                session
                    .queued_messages
                    .iter()
                    .position(|queued| !queued.is_agent_owned() && ids.contains(&queued.id))
            });
            let index = explicitly_requested.or_else(|| {
                if stopped {
                    return None;
                }
                session
                    .queued_messages
                    .iter()
                    .position(|queued| !queued.is_agent_owned())
            })?;
            let queued = &session.queued_messages[index];
            if pending_removals.contains(&queued.id)
                || (explicitly_requested.is_none() && paused.contains(&queued.id))
            {
                return None;
            }
            Some(session.queued_messages.remove(index))
        }) else {
            return;
        };
        let queued_id = message.id;
        if let Some(session) = self.state.session_mut(session_id) {
            session.messages.retain(|message| message.id != queued_id);
        }
        let mut submission = ComposerSubmission::from_queued_message(message);
        submission.annotations = self
            .queued_annotations
            .remove(&queued_id)
            .unwrap_or_default();
        self.submit_submission_for_session(session_id, submission, cx);
    }

    pub(super) fn submit_submission_for_session(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        self.capture_submission_configuration(session_id, &mut submission);
        submission.queued_id.get_or_insert_with(Uuid::new_v4);
        // This intent supersedes the older one held by a sign-in terminal.
        self.sandbox_pending_submissions.remove(&session_id);
        if let Some(check) = self.runtime_submission_checks.get_mut(&session_id) {
            check.push(submission);
            self.refresh_runtime_submission_indicator(session_id, cx);
            return;
        }
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id);
        let runtime = self.runtimes.get(&session_id);
        if let Some(turn_id) = self.ready_runtime_resume(session_id) {
            let continuation = submission.hidden && submission.prompt == CONTINUE_PROMPT;
            if !continuation
                || runtime.is_some()
                || !session.is_some_and(|s| matches_interrupted_turn(s, turn_id))
            {
                self.pending_runtime_resumes.remove(&session_id);
                if continuation {
                    return;
                }
            }
        }
        let remote_runtime = runtime.and_then(|runtime| runtime.driver.daemon_runtime_id());
        let eligible = session.is_some_and(|session| {
            session.detail_loaded
                // Private tasks have no durable detail to reload. Preserve
                // their existing in-memory send and recovery path.
                && !session.incognito
                && !session.boss_managed
                && !session.uses_antigravity_terminal()
                && (remote_runtime.is_some() || (runtime.is_none() && session.has_started()))
                && !self.submission_preparations.contains(&session_id)
                && !self.control_runtime_starts.contains(&session_id)
                && !self.runtime_attach_pending.contains(&session_id)
        });
        let offline = matches!(self.daemons.session_owner(session_id),
            waku_client::DaemonKey::Remote(host) if !self.remote_host_connected(host));
        let daemon = (!offline)
            .then(|| self.daemons.daemon_for_session(session_id))
            .flatten();
        if !eligible || daemon.is_none() {
            self.submit_validated_submission_for_session(session_id, submission, false, cx);
            return;
        }
        let session = session.expect("eligible submission has a session");
        let token = Uuid::new_v4();
        let last_turn = session.turns.last().map(|turn| (turn.id, turn.turn_count));
        // A saved scroll anchor can point into the middle of the task. Ask
        // for a fresh tail before appending, even if turn metadata matches.
        let at_tail = self
            .transcript_views
            .get(&session_id)
            .is_none_or(|view| !view.has_more_after)
            && session.pending_provider_context.is_none()
            && session.workspace_moved_from.is_none()
            && session.workspace_move.is_none();
        let command = waku_client::Command::CheckSubmission {
            project_id: session.project_id,
            provider: session.provider,
            history_generation: session.history_generation,
            last_turn_id: last_turn.filter(|_| at_tail).map(|(id, _)| id),
            last_turn_count: last_turn.map_or(0, |(_, count)| count),
            interrupted: session
                .turns
                .last()
                .is_some_and(|turn| turn.status == TurnStatus::Interrupted),
        };
        let mut check = RuntimeSubmissionCheck {
            token,
            last_turn,
            runtime_id: remote_runtime,
            busy: session.is_busy(),
            mode: session.runtime_mode,
            workspace: session.workspace.clone(),
            environment: session.environment(),
            retries: 0,
            deadline: Instant::now() + Duration::from_secs(20),
            worker: None,
            provider: session.provider,
            history_generation: session.history_generation,
            project_id: session.project_id,
            cwd: self
                .workspace_path_for_session(session)
                .map(Path::to_path_buf),
            submissions: VecDeque::new(),
            previews: Vec::new(),
        };
        check.push(submission);
        let reveal_preview = !check.previews.is_empty()
            && self.transcript_session_id() == Some(session_id)
            && !send_holds_transcript_position(
                self.state.transcript_keep_scroll_on_send,
                self.transcript_rests_at_tail_now(),
                self.transcript_is_scrolled.get() && !self.transcript_anchor_following.get(),
                self.transcript_watches_latest_turn(),
            );
        let preview_id = check.previews.first().map(|preview| preview.id);
        self.runtime_submission_checks.insert(session_id, check);
        self.refresh_runtime_submission_indicator(session_id, cx);
        if reveal_preview
            && let Some(row) = self.transcript_row_kinds.borrow().iter().position(|row| {
                matches!(row, TranscriptRowKind::PendingPrompt(id) if Some(*id) == preview_id)
            })
        {
            self.active_transcript_rows().scroll_to_reveal_item(row);
            // The send has already moved the viewport. A snapshot arriving
            // before or after admission must not replay the activation landing.
            if self
                .transcript_landing
                .as_ref()
                .is_some_and(|(id, _)| *id == session_id)
            {
                self.transcript_landing = None;
            }
        }
        let daemon = daemon.expect("eligible submission has a connected daemon");
        self.run_runtime_submission_check(session_id, daemon, command, cx);
    }

    fn run_runtime_submission_check(
        &mut self,
        session_id: Uuid,
        daemon: waku_client::DaemonSupervisor,
        command: waku_client::Command,
        cx: &mut Context<Self>,
    ) {
        let check = self
            .runtime_submission_checks
            .get_mut(&session_id)
            .expect("pending check");
        let token = check.token;
        let remote_runtime = check.runtime_id;
        let retries = check.retries;
        let deadline = check.deadline;
        let executor = cx.background_executor().clone();
        check.worker = Some(cx.spawn(async move |waku, cx| {
            if retries > 0 {
                executor.timer(Duration::from_millis(100 << retries)).await;
            }
            // Keep reconnect waits on the cancellable task. An already
            // issued read-only RPC may finish after Stop, but cannot dispatch.
            let mut backoff = Duration::from_millis(100);
            let mut requested_retry = false;
            let result = loop {
                let client = daemon.client();
                if !client.is_disconnected() {
                    let lookup_client = client.clone();
                    let command = command.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            check_submission_runtime(
                                &lookup_client,
                                session_id,
                                remote_runtime,
                                command,
                            )
                        })
                        .await;
                    if !client.is_disconnected() {
                        break result;
                    }
                }
                if Instant::now() >= deadline {
                    break Err(anyhow::anyhow!("Goddard daemon is disconnected"));
                }
                if !requested_retry {
                    daemon.retry_connection();
                    requested_retry = true;
                }
                executor.timer(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(1));
            };
            let _ = waku.update(cx, |waku, cx| {
                waku.finish_runtime_submission_check(session_id, token, result, cx);
            });
        }));
    }

    pub(super) fn refresh_runtime_submission_indicator(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.transcript_session_id() == Some(session_id) {
            if self.transcript_boss_chat_key().is_none()
                && self.transcript_row_kinds.borrow().len()
                    == self.active_transcript_rows().item_count()
            {
                let previous_kinds = self.transcript_row_kinds.borrow().clone();
                self.splice_active_transcript_rows_after_visibility_change(&previous_kinds);
            } else {
                self.sync_transcript_rows();
            }
        }
        cx.notify();
    }

    pub(super) fn recover_runtime_submissions(
        &mut self,
        session_id: Uuid,
        project_id: Uuid,
        submissions: VecDeque<ComposerSubmission>,
        cx: &mut Context<Self>,
    ) {
        // A delayed failure must not replace text or attachments typed since
        // the send, nor the composer belonging to a newly selected task.
        let task_available = self.state.sessions.iter().any(|session| {
            session.id == session_id && session.archived_at.is_none() && !session.quarantined
        });
        let target = if task_available {
            crate::persistence::ComposerDraftTarget::Session { session_id }
        } else {
            crate::persistence::ComposerDraftTarget::NewSession { project_id }
        };
        let restore_here = task_available
            && submissions.len() == 1
            && self.state.selected_session == Some(session_id)
            && !self.side_chat_composers.contains_key(&session_id)
            && self.composer.read(cx).content(cx).is_empty()
            && self.composer_attachments.is_empty()
            && self.composer_inline_atoms.is_empty();
        for submission in submissions.into_iter().rev() {
            if submission.from_durable_queue && task_available {
                self.park_unconfirmed_follow_up(session_id, submission);
                continue;
            }
            if submission.hidden {
                continue;
            }
            if restore_here {
                self.restore_composer_submission(session_id, submission, cx);
            } else {
                let id = submission.queued_id.unwrap_or_else(Uuid::new_v4);
                self.state
                    .remote_submission_drafts
                    .retain(|draft| draft.id != id);
                self.state.saved_drafts.insert(
                    0,
                    crate::persistence::SavedDraft {
                        id,
                        target,
                        project_id,
                        draft: submission.recovery_draft(),
                        created_at: unix_time(),
                        hidden: false,
                    },
                );
            }
        }
        self.save();
    }

    pub(super) fn park_unconfirmed_follow_up(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
    ) {
        let Some(session) = self.state.session_mut(session_id) else {
            return;
        };
        let annotations = std::mem::take(&mut submission.annotations);
        let message = submission.into_queued_message();
        if !annotations.is_empty() {
            self.queued_annotations.insert(message.id, annotations);
        }
        self.paused_desktop_queue_sends.insert(message.id);
        if !session
            .queued_messages
            .iter()
            .any(|queued| queued.id == message.id)
        {
            session.queued_messages.insert(0, message);
        }
    }

    pub(super) fn cancel_session_turn(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if matches!(
            self.pending_runtime_resumes.remove(&session_id),
            Some(RuntimeResume::Loading(_))
        ) && self.session_hydrations.contains(session_id)
        {
            self.pending_session_cancels.insert(session_id);
        }
        self.runtime_attach_misses.remove(&session_id);
        // Invalidate the lookup before Stop so its late response cannot send.
        // Signal the provider before restoring drafts or saving local state.
        let check = self.runtime_submission_checks.remove(&session_id);
        self.cancel_session_turn_inner(session_id, cx);
        if let Some(check) = check {
            self.recover_runtime_submissions(session_id, check.project_id, check.submissions, cx);
            self.refresh_runtime_submission_indicator(session_id, cx);
        }
    }

    fn finish_runtime_submission_check(
        &mut self,
        session_id: Uuid,
        token: Uuid,
        result: anyhow::Result<SubmissionRuntime>,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_submission_checks
            .get(&session_id)
            .map(|check| check.token)
            != Some(token)
        {
            return;
        }
        let check = self
            .runtime_submission_checks
            .remove(&session_id)
            .expect("matching check");
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id);
        let runtime = self.runtimes.get(&session_id);
        let local_runtime = runtime.and_then(|runtime| runtime.driver.daemon_runtime_id());
        let material_change = |session: &AgentSession| {
            if session.provider != check.provider {
                Some("provider")
            } else if session.project_id != check.project_id
                || session.workspace != check.workspace
                || session.environment() != check.environment
                || self.workspace_path_for_session(session) != check.cwd.as_deref()
            {
                Some("workspace")
            } else if session.runtime_mode != check.mode {
                Some("permissions")
            } else if session.history_generation != check.history_generation {
                Some("history")
            } else if session.archived_at.is_some() || session.quarantined {
                Some("availability")
            } else {
                None
            }
        };
        let category = session
            .map_or(Some("availability"), &material_change)
            .or_else(|| {
                result
                    .as_ref()
                    .ok()
                    .and_then(|result| material_change(&result.session))
            })
            .or_else(|| match result.as_ref().err()?.to_string().as_str() {
                "the task workspace changed" => Some("workspace"),
                "the task provider changed" => Some("provider"),
                "the task history changed" => Some("history"),
                "the task is no longer available" => Some("availability"),
                _ => None,
            });
        if let Some(category) = category {
            eprintln!("submission check category={category} outcome=retained");
        }
        let transient = session.is_some_and(|session| {
            session.turns.last().map(|turn| (turn.id, turn.turn_count)) != check.last_turn
                || session.is_busy() != check.busy
                || local_runtime != check.runtime_id
                || result.as_ref().is_ok_and(|result| {
                    (result.refresh.is_none() && result.session.is_busy() != session.is_busy())
                        || (result.runtime_id == local_runtime
                            && runtime.is_some_and(|runtime| runtime.driver.daemon_disconnected()))
                })
        }) || result.as_ref().is_err_and(|error| {
            matches!(
                error.to_string().as_str(),
                "the previous turn has not settled" | "the task is still reconnecting"
            )
        });
        if category.is_none()
            && transient
            && check.retries < 3
            && Instant::now() < check.deadline
            && let Some(session) = session
            && let Some(daemon) = self.daemons.daemon_for_session(session_id)
        {
            let command = waku_client::Command::CheckSubmission {
                project_id: check.project_id,
                provider: check.provider,
                history_generation: check.history_generation,
                last_turn_id: None,
                last_turn_count: 0,
                interrupted: false,
            };
            let mut check = check;
            check.runtime_id = local_runtime;
            check.last_turn = session.turns.last().map(|turn| (turn.id, turn.turn_count));
            check.busy = session.is_busy();
            check.retries += 1;
            eprintln!(
                "submission check category=turn_or_runtime outcome=recheck attempt={}",
                check.retries
            );
            self.runtime_submission_checks.insert(session_id, check);
            self.run_runtime_submission_check(session_id, daemon, command, cx);
            return;
        }
        let result = result.and_then(|mut result| {
            self.pending_task_metadata.overlay(&mut result.session);
            if let Some(category) = category.or_else(|| material_change(&result.session)) {
                if category == "availability" {
                    anyhow::bail!("the task is no longer available");
                }
                anyhow::bail!(
                    "the task's {category} changed. Review the task before sending again"
                );
            }
            anyhow::ensure!(!transient, "the task is still changing");
            if let Some(local) = session
                && result.session.metadata_revision <= local.metadata_revision
            {
                use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataField};
                TaskMetadataEdit::capture(TaskMetadataField::Configuration, local)
                    .apply(&mut result.session);
            }
            Ok(result)
        });
        if check.retries > 0 {
            eprintln!(
                "submission check attempt={} outcome={}",
                check.retries,
                if result.is_ok() {
                    "validated"
                } else {
                    "retained"
                }
            );
        }
        let mut submissions = check.submissions;
        if let Some(turn_id) = self.ready_runtime_resume(session_id) {
            // The hidden nudge belongs only to this orphan. Never queue it
            // behind a replacement owner or a newer transcript.
            let still_orphaned = result.as_ref().is_ok_and(|checked| {
                checked.runtime_id.is_none()
                    && !checked.session.is_busy()
                    && checked.session.history_generation == check.history_generation
                    && (checked.refresh.is_none()
                        || matches_interrupted_turn(&checked.session, turn_id))
                    && session.is_some_and(|s| matches_interrupted_turn(s, turn_id))
            });
            if !still_orphaned {
                self.pending_runtime_resumes.remove(&session_id);
                submissions.pop_front_if(|submission| {
                    submission.hidden && submission.prompt == CONTINUE_PROMPT
                });
                if let Err(error) = &result
                    && submissions.is_empty()
                {
                    self.show_toast(format!("Could not resume the interrupted task: {error}"));
                    self.refresh_runtime_submission_indicator(session_id, cx);
                    return;
                }
            }
        }
        match result {
            Ok(SubmissionRuntime {
                runtime_id,
                mut session,
                refresh,
            }) => {
                let replaced = runtime_id != check.runtime_id;
                if replaced {
                    // Drop the old attachment without closing another client's runtime.
                    self.runtimes.remove(&session_id);
                    self.cancel_drains.remove(&session_id);
                    self.mark_background_work_lost(session_id);
                }
                if let Some(view) = refresh {
                    let existing = self
                        .state
                        .sessions
                        .iter_mut()
                        .find(|session| session.id == session_id)
                        .expect("unchanged task exists");
                    carry_local_follow_ups(
                        std::mem::take(&mut existing.queued_messages),
                        &mut session,
                    );
                    *existing = *session;
                    self.transcript_views.insert(session_id, view);
                    self.stale_task_details.remove(&session_id);
                    self.invalidate_checkpoint_refs();
                    if self.state.selected_session == Some(session_id) {
                        self.reset_visible_state();
                        self.reset_transcript_rows(self.transcript_row_count());
                    }
                }
                if replaced && runtime_id.is_some() {
                    // The existing attachment path serializes subscription
                    // creation. Preserve user order while it binds the new owner.
                    let mut durable = Vec::new();
                    for submission in submissions {
                        if submission.from_durable_queue {
                            durable.push(submission);
                        } else {
                            self.enqueue_follow_up_submission(session_id, submission, cx);
                        }
                    }
                    for submission in durable.into_iter().rev() {
                        let queued_id = submission.queued_id;
                        self.park_unconfirmed_follow_up(session_id, submission);
                        if let Some(id) = queued_id {
                            self.paused_desktop_queue_sends.remove(&id);
                        }
                    }
                    self.start_runtime_attachment(session_id, cx);
                    self.defer_queue_drain(session_id);
                    self.refresh_runtime_submission_indicator(session_id, cx);
                    return;
                }
            }
            Err(error) => {
                self.recover_runtime_submissions(session_id, check.project_id, submissions, cx);
                self.show_toast(format!(
                    "Could not send this message: {error}. Your message was kept."
                ));
                self.refresh_runtime_submission_indicator(session_id, cx);
                return;
            }
        }
        let allow_window = self.transcript_views.contains_key(&session_id);
        while let Some(submission) = submissions.pop_front() {
            self.submit_validated_submission_for_session(session_id, submission, allow_window, cx);
        }
        self.refresh_runtime_submission_indicator(session_id, cx);
    }

    fn submit_validated_submission_for_session(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        allow_window: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && !self.session_detail_is_ready(session))
        {
            if self.ready_runtime_resume(session_id).is_some() && submission.hidden {
                self.defer_queue_drain(session_id);
            } else if submission.from_durable_queue {
                self.park_unconfirmed_follow_up(session_id, submission);
            } else {
                self.restore_composer_submission(session_id, submission, cx);
            }
            self.ensure_session_loaded(session_id, cx);
            cx.notify();
            return;
        }
        self.capture_submission_configuration(session_id, &mut submission);
        if self.response_fork_preparations.contains_key(&session_id) {
            if submission.from_durable_queue {
                self.park_unconfirmed_follow_up(session_id, submission);
            }
            return;
        }
        // A fresh send supersedes whatever the sign-in gate parked — the
        // exit path must not resurrect the older prompt on top of this one.
        self.sandbox_pending_submissions.remove(&session_id);
        let selected = self.transcript_session_id() == Some(session_id);
        // Submitting to an offline remote is use: hold the submission, run
        // the interactive connect, and send when the daemon lands. A failed
        // or cancelled attempt restores the composer.
        if let waku_client::DaemonKey::Remote(host) = self.daemons.session_owner(session_id)
            && !self.remote_host_connected(host)
            && self
                .state
                .sessions
                .iter()
                .any(|session| session.id == session_id)
        {
            if let Err((error, recovery)) =
                self.checkpoint_remote_submission(session_id, &mut submission)
            {
                if self.state.selected_session == Some(session_id)
                    || self.side_chat_composers.contains_key(&session_id)
                {
                    self.restore_composer_submission(session_id, submission, cx);
                } else {
                    // A background queue drain must not overwrite the current
                    // composer's unrelated input when its checkpoint fails.
                    self.state.saved_drafts.insert(0, recovery);
                }
                self.show_toast(format!("Could not save waiting prompt: {error}"));
                cx.notify();
                return;
            }
            self.pending_remote_submissions
                .entry(host)
                .or_default()
                .push((session_id, submission));
            self.use_remote_host(host, cx);
            cx.notify();
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if !allow_window && self.transcript_views.contains_key(&session_id) {
            // Keep the draft if a concurrent attachment deferred validation.
            self.restore_composer_submission(session_id, submission, cx);
            cx.notify();
            return;
        }
        // An expired employee owns no runtime to start — a prompt or steer
        // re-enters admission instead and resumes the same transcript once
        // a slot frees. Sending it through the provider launch path only
        // surfaces the roster's refusal as a failed start.
        if self.boss_ui.expired.contains(&session_id) {
            self.submit_expired_employee_submission(session_id, submission, cx);
            return;
        }
        // A queued employee is only an unstarted shell. Sending through the
        // ordinary composer path would issue `Start` and create a provider
        // runtime without going through summon admission. Park the prompt on
        // its ticket instead; dispatch will deliver it with the assignment.
        if !submission.hidden
            && let Some(key) = self.boss_ui.states.iter().find_map(|(key, state)| {
                state
                    .employees
                    .iter()
                    .any(|employee| {
                        employee.session_id == session_id
                            && employee.lifecycle()
                                == waku_protocol::boss::EmployeeLifecycle::Queued
                    })
                    .then_some(*key)
            })
        {
            let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
                self.restore_composer_submission(session_id, submission, cx);
                self.show_toast(tr!("errors.daemon_disconnected"));
                return;
            };
            let operation = waku_client::boss::BossOperation::Control {
                session_id,
                action: waku_client::boss::EmployeeControl::Prompt {
                    decision_summary: None,
                    prompt: submission.prompt.clone(),
                    delivery: Some(waku_client::AgentPromptDelivery::Queue),
                },
            };
            cx.spawn(async move |waku, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        client.request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::Boss { operation },
                        )
                    })
                    .await;
                let _ = waku.update(cx, move |waku, cx| {
                    if let Err(error) = result {
                        waku.restore_composer_submission(session_id, submission, cx);
                        waku.show_toast(error.to_string());
                    }
                });
            })
            .detach();
            return;
        }
        // Wait for the checkpoint, runtime, workspace, and settings to be
        // ready before sending. An explicit send after Stop keeps its own
        // queue entry eligible while the earlier follow-ups stay parked.
        let waiting_for_cancel = self.session_is_draining_cancel(session_id);
        if self.ending_checkpoint_pending(session_id)
            || self.control_runtime_starts.contains(&session_id)
            || self.runtime_attach_pending.contains(&session_id)
            || self.worktree_move_pending.contains(&session_id)
            || waiting_for_cancel
            || self.runtimes.get(&session_id).is_some_and(|runtime| {
                runtime.options_in_flight.is_some() || runtime.options_deferred
            })
        {
            if self.ready_runtime_resume(session_id).is_some() && submission.hidden {
                self.defer_queue_drain(session_id);
                return;
            }
            if (!submission.hidden || submission.prompt == CONTINUE_PROMPT)
                && (waiting_for_cancel || Self::latest_turn_was_user_stopped(session))
                && !session.is_busy()
            {
                let id = *submission.queued_id.get_or_insert_with(Uuid::new_v4);
                self.stopped_queue_sends
                    .entry(session_id)
                    .or_default()
                    .insert(id);
            }
            self.enqueue_follow_up_submission(session_id, submission, cx);
            self.defer_queue_drain(session_id);
            return;
        }
        if session.status.is_busy() {
            self.enqueue_follow_up_submission(session_id, submission, cx);
            return;
        }
        if session.uses_antigravity_terminal() {
            return;
        }
        let prompt = submission.prompt.clone();
        let hidden = submission.hidden;
        let human_prompt = submission.human_prompt();
        let has_input = !hidden
            && !submission
                .display_content
                .as_deref()
                .unwrap_or(&submission.prompt)
                .trim()
                .is_empty();
        let next_turn_count = if allow_window {
            session.turns.last().map_or(1, |turn| turn.turn_count + 1)
        } else {
            session.turns.len() + 1
        };
        let provider = session.provider.id();
        let model = self
            .session_options(session)
            .model
            .unwrap_or_else(|| "default".into());
        let workspace_kind = if session.workspace.is_worktree() {
            "worktree"
        } else {
            "local"
        };
        let attachment_count = submission.attachments.len();
        let project_id = session.project_id;
        let workspace = session.workspace.clone();
        let allow_worktree_creation =
            !session.has_started() && !self.runtimes.contains_key(&session_id);
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .or_else(|| self.boss_ui.projects.get(&project_id))
            .cloned()
        else {
            if submission.from_durable_queue {
                self.park_unconfirmed_follow_up(session_id, submission);
                self.show_toast(tr!("errors.prepare_task_project_not_found"));
            } else if self.duo.session_id() == Some(session_id) {
                self.restore_composer_submission(session_id, submission, cx);
                self.record_duo_error(tr!("errors.prepare_task_project_not_found"), cx);
            } else if selected {
                self.restore_composer_submission(session_id, submission, cx);
                self.show_toast(tr!("errors.prepare_task_project_not_found"));
            }
            cx.notify();
            return;
        };
        let projectless = project.is_projectless();
        // A renamed or deleted folder would surface as an opaque spawn or
        // Git failure in `prepare_submission`. A submission is a one-shot
        // user action, so one synchronous stat is the cheapest correct
        // check — and it catches folders that went missing after the last
        // reconciliation pass.
        if !projectless && !self.is_remote_project(project_id) && !project.path.is_dir() {
            self.missing_projects.insert(project_id);
            if submission.from_durable_queue {
                self.park_unconfirmed_follow_up(session_id, submission);
            } else if selected {
                self.restore_composer_submission(session_id, submission, cx);
            }
            self.show_toast_with_tone(
                tr!(
                    "errors.project_folder_missing",
                    name = project.display_name()
                ),
                ToastTone::Alert,
                Some(ToastAction {
                    label: tr!("project.locate").into(),
                    kind: ToastActionKind::RelocateProject(project_id),
                }),
            );
            cx.notify();
            return;
        }
        // An Auto draft resolves its provider/model through the evaluation
        // route inside `prepare_submission`; a concrete pick keeps the direct
        // request. Either way the start waits for the daemon's answer on the
        // background executor — the plan captured here is the UI-thread half.
        let session_start = (!self.runtimes.contains_key(&session_id)).then(|| {
            let provisional_cwd = self
                .workspace_path_for_session(session)
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default();
            if routing::pending_auto_route(session)
                && !self.managed_session_is_boss(self.daemons.session_owner(session.id), session.id)
            {
                self.route_start_plan_for_session(
                    session,
                    submission.human_prompt(),
                    &project,
                    provisional_cwd,
                )
                .map(|plan| routing::SessionStartPlan::Routed(Box::new(plan)))
                .unwrap_or_else(|| {
                    routing::SessionStartPlan::Direct(Err(anyhow::anyhow!(
                        "the task's daemon is not connected"
                    )))
                })
            } else {
                routing::SessionStartPlan::Direct(
                    self.driver_start_request_for_session(session, provisional_cwd)
                        .and_then(|mut request| {
                            if let Some(configuration) = &submission.configuration {
                                anyhow::ensure!(
                                    request.provider == configuration.provider,
                                    "the prompt's selected provider changed before startup"
                                );
                                let options = &configuration.options;
                                request.options.mode = options.mode;
                                request.options.model.clone_from(&options.model);
                                request
                                    .options
                                    .reasoning_effort
                                    .clone_from(&options.reasoning_effort);
                                request
                                    .options
                                    .service_tier
                                    .clone_from(&options.service_tier);
                                request
                                    .options
                                    .context_window
                                    .clone_from(&options.context_window);
                            }
                            Ok(request)
                        }),
                )
            }
        });
        // Auto tasks may adjust effort and, when enabled and actionable,
        // hand off between Hard and Medium using the settled context plus
        // the next request. Hidden internal nudges skip the judgment.
        let turn_route = (self.runtimes.contains_key(&session_id) && !hidden)
            .then(|| self.route_turn_plan_for_session(session, submission.human_prompt()))
            .flatten();
        // Decide before synchronizing or changing rows can invalidate the tail's
        // measured bounds. An explicit reader scroll survives an unmeasured tail.
        let hold_scroll_position = selected
            && send_holds_transcript_position(
                self.state.transcript_keep_scroll_on_send,
                self.transcript_rests_at_tail_now(),
                self.transcript_is_scrolled.get() && !self.transcript_anchor_following.get(),
                self.transcript_watches_latest_turn(),
            );
        // Busy is visible before any Git work begins. The separate transient
        // set keeps this non-cancellable phase visually distinct from a
        // connecting provider, whose runtime already has a working Stop path.
        //
        // The turn also begins now, not once preparation settles: the sent
        // message and its working indicator belong in the transcript the
        // moment the submission is accepted — a first prompt otherwise leaves
        // the empty state on screen for as long as a `git add -A` takes.
        // Preparation failure unwinds the turn and restores the prompt.
        if selected {
            self.sync_transcript_rows();
        }
        let previous_kinds = if selected {
            self.transcript_row_kinds.borrow().clone()
        } else {
            Vec::new()
        };
        // A selection only counts as recently used once a session is actually
        // started with it, so the first turn records the picker's combo —
        // keyed on model+effort, with fast remembered on that entry. An Auto
        // draft's carryover never runs — the routed combo records instead,
        // once the decision lands.
        let first_model_use =
            (updates_new_task_defaults(session) && !session.has_started() && !session.auto_route)
                .then(|| self.session_model_combo(session))
                .flatten()
                .map(|(model_id, effort, fast)| (session.provider, model_id, effort, fast));
        let (transcript_anchor, sent_message_id, preparation_turn) =
            if let Some(session) = self.state.session_mut(session_id) {
                // A hidden prompt is not user input: no title, no anchor, and no
                // transcript row — the turn's work lands on the tail instead.
                if !hidden {
                    session.set_title_from_prompt(&human_prompt);
                }
                let turn_id = if hidden && prompt == CONTINUE_PROMPT {
                    let resume_model = submission
                        .configuration
                        .as_ref()
                        .and_then(|configuration| configuration.options.model.as_deref());
                    session.begin_resumed_turn(&prompt, resume_model)
                } else if hidden {
                    session.begin_hidden_turn(&prompt)
                } else {
                    session.begin_turn_with_presentation(
                        &prompt,
                        submission.display_content.clone(),
                        submission.attachments.clone(),
                        submission.message_atoms.clone(),
                    )
                };
                if allow_window
                    && let Some(turn) = session.turns.last_mut()
                {
                    turn.turn_count = next_turn_count;
                }
                // A submission drained out of the follow-up queue sends under
                // its chip's id: `adopt_submitted_prompt` retires a queue
                // entry whose id arrives as the delivered message id, so the
                // daemon's stored copy consumes the chip in the same write —
                // a restart can no longer rehydrate and resend it.
                if let Some(queued_id) = submission.queued_id
                    && let Some(message) = session.messages.iter_mut().rev().find(|message| {
                        message.turn_id == Some(turn_id) && message.role == MessageRole::User
                    })
                {
                    message.id = queued_id;
                }
                session.status = SessionStatus::Connecting;
                session.updated_at = unix_time();
                (
                    (selected && !hidden).then_some(TranscriptAnchor {
                        session_id,
                        turn_id,
                    }),
                    session
                        .messages
                        .iter()
                        .rev()
                        .find(|message| {
                            message.turn_id == Some(turn_id) && message.role == MessageRole::User
                        })
                        .map(|message| message.id),
                    Some(turn_id),
                )
            } else {
                (None, None, None)
            };
        if hidden
            && let Some(id) = preparation_turn
            && self.ready_runtime_resume(session_id).is_some()
        {
            self.pending_runtime_resumes
                .insert(session_id, RuntimeResume::Dispatching(id));
        }
        if let Some((provider, model_id, effort, fast)) = first_model_use {
            self.state
                .record_model_use(provider, &model_id, effort, fast);
        }
        if let Some(message_id) = sent_message_id {
            self.record_sent_annotations(session_id, message_id, &submission.annotations);
        }
        self.analytics
            .track(crate::analytics::Event::TurnSubmitted {
                provider,
                model,
                turn_number: next_turn_count,
                workspace: workspace_kind,
                projectless,
                attachment_count,
                has_input,
            });
        self.submission_preparations.insert(session_id);
        if submission.from_durable_queue {
            self.desktop_queue_preparations
                .insert(session_id, submission.clone());
        }
        let stage_slot = Arc::new(AtomicU8::new(SubmissionStage::Workspace as u8));
        self.submission_stages
            .insert(session_id, stage_slot.clone());
        if selected {
            self.activities_expanded.clear();
            self.expanded_activity_items.clear();
            self.expanded_turns.clear();
            self.expanded_trigger_groups.clear();
            self.expanded_changed_files.clear();
            self.changed_files_diff_hover = None;
            self.changed_files_diffs.clear();
            self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
            self.transcript_control_focuses.borrow_mut().clear();
            self.message_edit = None;
            self.hide_toast();
            // Keep-scroll-on-send leaves a reader parked above the tail where
            // they are: no new anchor and no scroll, so the list on screen
            // keeps its position and the turn streams in below the fold.
            // `transcript_anchor` stays as it was because it picks which list
            // renders — replacing or clearing it would swap scroll state. A
            // viewport on the latest turn or at the measured bottom takes
            // the normal jump; otherwise missing tail bounds retain an
            // explicit reader scroll.
            if hold_scroll_position {
                self.transcript_anchor_following.set(false);
                self.splice_transcript_rows_after_visibility_change(&previous_kinds);
            } else {
                let compact = self.state.transcript_compact_on_send;
                // A late snapshot or runtime attach can reset the rows and
                // reapply the session's activation landing. The send's jump
                // supersedes that old position, including for future resets.
                self.transcript_landing = Some((
                    session_id,
                    if hidden || compact {
                        TranscriptLanding::Tail
                    } else {
                        TranscriptLanding::LastTurn
                    },
                ));
                let was_anchored = self.transcript_anchor.get().is_some();
                self.transcript_anchor
                    .set(if compact { None } else { transcript_anchor });
                if was_anchored != self.transcript_anchor.get().is_some() {
                    // The inactive list can lag behind streaming appends.
                    // Reconcile it before applying the new turn's row splice.
                    self.active_transcript_rows().reset(previous_kinds.len());
                }
                if hidden || compact {
                    // Hidden prompts have no row to anchor. Compact sends use
                    // the bottom-aligned list, so the prompt sits above the
                    // composer and new activity immediately moves it upward.
                    self.transcript_anchor_end_space.set(Pixels::ZERO);
                    self.transcript_anchor_following.set(false);
                    self.splice_transcript_rows_after_visibility_change(&previous_kinds);
                    self.pin_transcript_to_tail();
                } else {
                    // Provisional reservation: the anchored list has no measured
                    // bounds until its first paint, and a zero end space cannot hold
                    // the sent row at the viewport top — without scroll room past the
                    // tail, the list clamps to its end and the prompt paints a frame
                    // at the bottom before the first measured frame lifts it. Seed a
                    // full viewport of end space instead; the overshoot is invisible
                    // under the top anchor and the first measured frame trues it up.
                    let mut provisional = self.transcript_rows.viewport_bounds().size.height;
                    if provisional <= Pixels::ZERO {
                        provisional = self.anchored_transcript_rows.viewport_bounds().size.height;
                    }
                    self.transcript_anchor_end_space.set(provisional);
                    self.transcript_anchor_following.set(true);
                    self.splice_transcript_rows_after_visibility_change(&previous_kinds);
                    self.scroll_transcript_to_anchor();
                }
            }
        }
        cx.notify();

        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            if self.duo.session_id() == Some(session_id) && !submission.from_durable_queue {
                self.finish_submission_preparation(
                    session_id,
                    submission,
                    Err(anyhow::anyhow!(tr!("errors.daemon_disconnected"))),
                    preparation_turn,
                    cx,
                );
                return;
            }
            if let Some(submission) = self.desktop_queue_preparations.remove(&session_id) {
                if let Some(session) = self.state.session_mut(session_id) {
                    if let Some(turn_id) = preparation_turn {
                        session.unwind_unstarted_turn(turn_id);
                    }
                    session.status = SessionStatus::Idle;
                }
                self.submission_preparations.remove(&session_id);
                self.submission_stages.remove(&session_id);
                self.park_unconfirmed_follow_up(session_id, submission);
                self.refresh_runtime_submission_indicator(session_id, cx);
            }
            self.show_toast(tr!("errors.daemon_disconnected"));
            return;
        };
        let sync_default_branch = self.state.new_worktree_sync_default_branch;
        let sync_branches = self.state.new_worktree_sync_branches.clone();
        let capture_checkpoints = self.session_captures_git_checkpoints(session_id);
        let checkpoint_generation = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map_or(0, |session| session.history_generation);
        // Incognito transcripts have no durable row after a daemon restart.
        // Existing persisted tasks already have a view baseline; only first
        // turns and incognito restarts need this startup registration.
        let task_registration = session_start.as_ref().and_then(|_| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .filter(|session| (!allow_window && session.turns.len() == 1) || session.incognito)
                .cloned()
        });
        cx.spawn(async move |waku, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    prepare_submission(
                        workspace_client,
                        project,
                        workspace,
                        allow_worktree_creation,
                        session_start,
                        turn_route,
                        task_registration,
                        session_id,
                        next_turn_count,
                        checkpoint_generation,
                        sync_default_branch,
                        sync_branches,
                        capture_checkpoints,
                        Some(stage_slot),
                    )
                })
                .await;
            let _ = waku.update(cx, move |waku, cx| {
                waku.finish_submission_preparation(
                    session_id,
                    submission,
                    prepared,
                    preparation_turn,
                    cx,
                );
            });
        })
        .detach();
    }

    fn finish_submission_preparation(
        &mut self,
        session_id: Uuid,
        submission: ComposerSubmission,
        prepared: anyhow::Result<PreparedSubmission>,
        expected_turn: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        // The marker alone cannot distinguish this preparation from a newer
        // one a resubmission started after an abandon — the active turn's id
        // can. A stale result carries a dead turn's workspace and provider;
        // discard it and close the runtime it spawned.
        let turn_matches = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| session.active_turn_id() == expected_turn);
        if !self.submission_preparations.contains(&session_id) || !turn_matches {
            if let Ok(PreparedSubmission {
                driver: Some(Ok(prepared)),
                ..
            }) = prepared
            {
                prepared.handle.close();
            }
            return;
        }
        self.desktop_queue_preparations.remove(&session_id);
        let auto_resume = matches!(
            self.pending_runtime_resumes.get(&session_id),
            Some(RuntimeResume::Dispatching(id)) if Some(*id) == expected_turn
        );
        if auto_resume {
            self.pending_runtime_resumes.remove(&session_id);
        }
        let selected = self.transcript_session_id() == Some(session_id);
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.submission_preparations.remove(&session_id);
                self.submission_stages.remove(&session_id);
                self.drain_pending_workspace_cleanups(cx);
                self.track_active_turn_outcome(
                    session_id,
                    crate::analytics::TurnOutcome::PreparationFailed,
                );
                if selected {
                    self.sync_transcript_rows();
                }
                let previous_kinds = if selected {
                    self.transcript_row_kinds.borrow().clone()
                } else {
                    Vec::new()
                };
                if let Some(session) = self.state.session_mut(session_id)
                    && session.status == SessionStatus::Connecting
                {
                    // The submission never reached a provider and its prompt
                    // returns to the composer, so the eagerly-begun turn and
                    // its message leave the transcript with it.
                    if let Some(turn_id) = session.active_turn_id() {
                        session.unwind_unstarted_turn(turn_id);
                    }
                    session.status = SessionStatus::Idle;
                }
                // An armed boss command leaves its own composer on screen —
                // the employee on view or the deliverable page — so the
                // target is never the selected session, and a refused send
                // would strand the typed prompt without this restore.
                let boss_send = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .is_some_and(|session| self.session_is_boss_owned(session));
                if selected {
                    if self
                        .transcript_anchor
                        .get()
                        .is_some_and(|anchor| anchor.session_id == session_id)
                    {
                        self.transcript_anchor.set(None);
                        self.transcript_anchor_following.set(false);
                    }
                    self.splice_transcript_rows_after_visibility_change(&previous_kinds);
                }
                let notice = workspace_preparation_notice(&error);
                eprintln!("task {session_id}: prompt preparation failed: {notice}");
                let needs_recovery = error.downcast_ref::<WorkspaceRecoveryRequired>().is_some();
                if submission.from_durable_queue {
                    self.park_unconfirmed_follow_up(session_id, submission);
                    self.show_toast(notice);
                } else if self.duo.session_id() == Some(session_id) {
                    self.restore_composer_submission(session_id, submission, cx);
                    self.record_duo_error(format!("Could not send Duo message: {error}"), cx);
                } else if selected || boss_send || needs_recovery {
                    if needs_recovery && !selected && !boss_send {
                        self.enqueue_follow_up_submission(session_id, submission, cx);
                    } else {
                        self.restore_composer_submission(session_id, submission, cx);
                    }
                    if needs_recovery {
                        self.show_workspace_recovery_notice(session_id);
                    } else {
                        self.show_toast(notice);
                    }
                }
                cx.notify();
                return;
            }
        };
        let PreparedSubmission {
            workspace,
            checkpoint_warning,
            lfs_warning,
            worktree_restored,
            driver: prepared_driver,
            started_route,
            turn_route,
        } = prepared;
        // The turn began at accept time; it must still be the untouched one
        // this preparation belongs to. The guard above already discarded
        // abandoned and superseded preparations, so a mismatch here means
        // the session moved on under it — the provider reported the turn
        // started, or another client settled it.
        let can_start = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| {
                session.status == SessionStatus::Connecting
                    && session.turns.last().is_some_and(|turn| {
                        Some(turn.id) == expected_turn
                            && turn.status == TurnStatus::Running
                            && !turn.provider_turn_started
                    })
            });
        if !can_start {
            self.submission_preparations.remove(&session_id);
            self.submission_stages.remove(&session_id);
            if let Some(Ok(prepared)) = prepared_driver {
                prepared.handle.close();
            }
            // The turn this preparation belonged to may still read running —
            // a session replaced under it never sends the prompt. Settle the
            // orphaned turn rather than leaving a spinner nobody owns.
            let unstarted_turn = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .and_then(|session| session.turns.last())
                .filter(|turn| {
                    Some(turn.id) == expected_turn
                        && turn.status == TurnStatus::Running
                        && !turn.provider_turn_started
                })
                .map(|turn| turn.id);
            if let Some(turn_id) = unstarted_turn {
                eprintln!(
                    "task {session_id} turn {turn_id}: task startup state changed before prompt dispatch"
                );
                self.fail_unstarted_turn(
                    session_id,
                    turn_id,
                    tr!("session.prompt_startup_failed"),
                    crate::analytics::TurnOutcome::StartFailed,
                    cx,
                );
            }
            self.drain_pending_workspace_cleanups(cx);
            cx.notify();
            return;
        }

        // Persist the configuration that startup actually used, including
        // provider defaults and fallback requests.
        if let Some(routing::StartedRoute {
            decision,
            service_tier,
            context_window,
        }) = started_route
        {
            let target = decision.target.clone();
            let (provider_changed, remember_defaults) = self
                .state
                .session_mut(session_id)
                .map(|session| {
                    let provider_changed = session.provider != target.provider;
                    session.provider = target.provider;
                    session.antigravity_acp |= target.provider == ProviderKind::Antigravity;
                    session.model.clone_from(&target.model);
                    session.route_decision = Some(decision);
                    session.auto_route = false;
                    if provider_changed {
                        session.agent_preset = None;
                    }
                    session.reasoning_effort.clone_from(&target.effort);
                    session.service_tier.clone_from(&service_tier);
                    session.context_window.clone_from(&context_window);
                    session.updated_at = unix_time();
                    (provider_changed, updates_new_task_defaults(session))
                })
                .unwrap_or_default();
            if remember_defaults {
                self.state.last_provider = target.provider;
                // The pick that ran was Auto — record it as last-used so the
                // next draft re-arms routing instead of the resolved model.
                self.state.last_auto_route = true;
                self.state.last_model.clone_from(&target.model);
                self.state.last_reasoning_effort = target.effort;
                self.state.last_service_tier = service_tier;
                self.state.last_context_window = context_window;
            }
            // Recency belongs to the combo that actually ran — the draft's
            // carryover was only a hint, so the routed selection records here.
            let routed_use = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id && updates_new_task_defaults(session))
                .and_then(|session| {
                    self.session_model_combo(session)
                        .map(|(model_id, effort, fast)| (session.provider, model_id, effort, fast))
                });
            if let Some((provider, model_id, effort, fast)) = routed_use {
                self.state
                    .record_model_use(provider, &model_id, effort, fast);
            }
            // Base the outcome on the daemon's registration. The edit can
            // advance the metadata revision without undoing concurrent edits.
            if let Some(Ok(prepared)) = prepared_driver.as_ref()
                && let Some(registered) = prepared.registered_session.as_deref()
            {
                self.sidebar_intents.remember_task(registered);
            }
            self.record_model_configuration(session_id, true);
            if provider_changed {
                self.refresh_composer_sources(cx);
            }
        }

        let workspace_changed = self.state.session_mut(session_id).is_some_and(|session| {
            let changed = session.workspace != workspace;
            session.workspace = workspace;
            changed
        });
        if selected && (workspace_changed || worktree_restored) {
            self.invalidate_workspace_queries(cx);
            self.reload_clean_right_panel_file_editors(cx);
            self.ensure_right_panel_terminals(cx);
        }
        if selected {
            self.sync_git_panel_workspace(cx);
        }
        if selected && worktree_restored {
            self.show_toast(tr!("session.worktree_recreated"));
        }
        let driver = match prepared_driver {
            None => self
                .runtimes
                .get(&session_id)
                .map(|runtime| runtime.driver.clone())
                .ok_or_else(|| anyhow::anyhow!(tr!("errors.prepared_runtime_unavailable"))),
            Some(Ok(prepared)) => Ok(self.install_prepared_driver(session_id, prepared)),
            Some(Err(error)) => Err(error),
        };
        self.invalidate_checkpoint_refs();
        if let Some(runtime) = self.runtimes.get_mut(&session_id) {
            runtime
                .pending_events
                .retain(|event| matches!(event, DriverEvent::BackgroundWork(_)));
            runtime.pending_steers.clear();
            runtime.stream_remeasure_pending = false;
            runtime.stream_phase = None;
            runtime.pending_permission = None;
            runtime.pending_daemon_request = None;
            runtime.pending_user_input = None;
            runtime.pending_computer_approval = None;
            runtime.last_active_at = Instant::now();
        }
        // The transcript already shows the turn — the prompt message, its
        // anchor, and the working indicator all landed at accept time. Only
        // preparation's own output surfaces here.
        if selected && let Some(warning) = checkpoint_warning {
            self.show_toast(warning);
        }
        if selected && let Some(warning) = lfs_warning {
            self.show_toast(warning);
        }
        let session = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id);
        let provider = session
            .map(|session| session.provider)
            .unwrap_or(self.state.last_provider);
        let workspace_path = session
            .and_then(|session| self.workspace_path_for_session(session))
            .map(Path::to_path_buf);
        // Provider syntax resolves here, at the seam between the transcript
        // and the transport. The user message keeps the typed slash form,
        // while templates expand and skills adopt provider-native syntax.
        // Claude's commands pass through untouched; its CLI owns expansion.
        // `#` mentions resolve here too, into titled GitHub links.
        // `submission` must stay whole: a sandbox sign-in gate failure
        // stashes it for the post-login resubmit.
        let catalog = session
            .map(|session| self.submission_catalog(session))
            .unwrap_or_else(|| self.slash_command_index.clone());
        let prompt = submission.prompt.clone();
        let driver_prompt = self.expand_work_item_references(
            workspace_path.as_deref(),
            &self.resolve_provider_submission(provider, &prompt, &catalog),
        );
        // The turn and its user message landed at accept time. Their ids go
        // with the prompt so every other client attached to the runtime
        // mirrors the same rows instead of minting its own.
        let (turn_id, message_id) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(submitted_prompt_identity)
            .unwrap_or((None, None));
        let message_id = message_id.or(submission.queued_id);
        let mut failed_to_start = false;
        match driver {
            Ok(driver) => {
                let mut configuration = submission.configuration.clone();
                if let Some(decision) = turn_route {
                    let previous = self
                        .state
                        .sessions
                        .iter()
                        .find(|s| s.id == session_id)
                        .map(|session| self.session_options(session));
                    self.apply_turn_route_decision(session_id, decision, cx);
                    let routed = self
                        .state
                        .sessions
                        .iter()
                        .find(|s| s.id == session_id)
                        .map(|session| self.session_options(session));
                    if previous != routed {
                        configuration = None;
                    }
                }
                // A provider switch stages the compacted context the new
                // provider needs; it precedes every other one-shot note so
                // the resumed-or-seeded session reads its history first.
                // Provider-facing only — the transcript keeps the user's
                // text and the marker message records the switch.
                let driver_prompt = match self
                    .state
                    .session_mut(session_id)
                    .and_then(AgentSession::take_provider_context)
                {
                    Some(context) => format!("{context}\n\n{driver_prompt}"),
                    None => driver_prompt,
                };
                // The first prompt after a move into a worktree warns the
                // resumed thread that its recorded paths now name a stale
                // checkout. Provider-facing only — the transcript keeps the
                // user's text.
                let driver_prompt = match self
                    .state
                    .session_mut(session_id)
                    .and_then(AgentSession::take_workspace_move_notice)
                {
                    Some(notice) => format!("{notice}\n\n{driver_prompt}"),
                    None => driver_prompt,
                };
                // A side chat's first turn tells the agent where its parent
                // transcript lives and how to reach it. The `read` mention
                // is unconditional — self/parent reads do not need the
                // cross-task flag — while `prompt` stays gated on it, and
                // the whole reach-out clause drops when the daemon cannot
                // deliver the CLI. Provider-facing only — the transcript
                // keeps the user's text, and the intro's own `turns` check
                // keeps it a first-turn note.
                let side_chat_intro = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .and_then(|session| {
                        let parent_id = session.side_chat_of?;
                        let cli_available = self
                            .daemon_for_session(session_id)
                            .is_some_and(|daemon| daemon.client().agent_cli_available());
                        self.state
                            .sessions
                            .iter()
                            .find(|parent| parent.id == parent_id)
                            .and_then(|parent| {
                                session.side_chat_intro(
                                    parent,
                                    self.state.agent_tools_enabled,
                                    cli_available,
                                )
                            })
                    });
                let driver_prompt = match side_chat_intro {
                    Some(intro) => format!("{intro}\n\n{driver_prompt}"),
                    None => driver_prompt,
                };
                let configuration = configuration.map(Ok).unwrap_or_else(|| {
                    self.state
                        .sessions
                        .iter()
                        .find(|s| s.id == session_id)
                        .ok_or_else(|| anyhow::anyhow!("the submitted task no longer exists"))
                        .map(|session| self.prompt_configuration(session))
                });
                let sent_configuration = configuration.as_ref().ok().cloned();
                let hidden = submission.hidden;
                let unread_at_send = self.state.unseen_completions.get(&session_id).copied();
                let attachments = submission.attachments.clone();
                let presentation = (!hidden
                    && (driver_prompt != submission.prompt
                        || submission.display_content.is_some()
                        || !submission.message_atoms.is_empty()
                        || submission.boss_reply.is_some()
                        || submission.from_durable_queue))
                    .then(|| waku_client::PromptPresentation {
                        boss_reply: submission.boss_reply,
                        content: (driver_prompt != submission.prompt)
                            .then(|| submission.prompt.clone()),
                        display_content: submission.display_content.clone(),
                        atoms: submission.message_atoms.clone(),
                        from_durable_queue: submission.from_durable_queue,
                    });
                let owner = driver.clone();
                let scope =
                    self.state
                        .sessions
                        .iter()
                        .find(|s| s.id == session_id)
                        .map(|session| {
                            (
                                session.project_id,
                                session.workspace.clone(),
                                session.environment(),
                                session.history_generation,
                                session.runtime_mode,
                                session.provider,
                            )
                        });
                let send = move |driver: &DriverHandle, configuration| {
                    driver.prompt_with_configuration(
                        driver_prompt.clone(),
                        configuration,
                        turn_id,
                        message_id,
                        hidden,
                        attachments.clone(),
                        presentation.clone(),
                    )
                };
                // Enqueue on the caller's turn so a later Stop or Close
                // cannot be overtaken by a delayed background send.
                let admitted = configuration.and_then(|configuration| send(&driver, configuration));
                let daemon = self.daemons.daemon_for_session(session_id);
                let executor = cx.background_executor().clone();
                cx.spawn(async move |waku, cx| {
                    let (mut delivered, missing) = cx
                        .background_executor()
                        .spawn(async move {
                            let delivered = wait_for_prompt_ack(admitted);
                            if delivered.is_err()
                                && let (Some(daemon), Some(submission_id)) = (daemon, message_id)
                            {
                                let rejected = delivered.as_ref().err().is_some_and(|error| {
                                    error.downcast_ref::<waku_client::RpcError>().is_some_and(|rpc| {
                                        rpc.message != "Goddard daemon disconnected"
                                    })
                                });
                                if !rejected {
                                    for delay in [0, 200, 400, 800] {
                                        if delay > 0 {
                                            executor.timer(Duration::from_millis(delay)).await;
                                        }
                                        let client = daemon.client();
                                        if !client.is_disconnected()
                                            && let Ok(waku_client::ResponsePayload::SubmissionAcceptance { accepted }) =
                                                client.request_with_timeout(
                                                    session_id, Uuid::nil(),
                                                    waku_client::Command::LookupSubmission { submission_id },
                                                    Some(Duration::from_secs(2)),
                                                )
                                        {
                                            eprintln!("submission delivery outcome={}", if accepted { "accepted_after_lookup" } else { "missing_after_lookup" });
                                            return if accepted { (Ok(()), false) } else { (delivered, true) };
                                        }
                                    }
                                    eprintln!("submission delivery outcome=unconfirmed_after_lookup");
                                }
                            }
                            (delivered, false)
                        })
                        .await;
                    if missing && let Some(configuration) = sent_configuration.clone() {
                        let retry = waku.update(cx, |waku, _| {
                            let current = waku.state.sessions.iter().find(|s| s.id == session_id)?;
                            let scope_matches = scope.as_ref().is_some_and(|original| {
                                *original == (
                                    current.project_id,
                                    current.workspace.clone(),
                                    current.environment(),
                                    current.history_generation,
                                    current.runtime_mode,
                                    current.provider,
                                )
                            }) && waku.workspace_path_for_session(current) == workspace_path.as_deref();
                            let runtime = waku.runtimes.get(&session_id)?;
                            if !scope_matches
                                || current.archived_at.is_some()
                                || !current.is_busy()
                                || turn_id.is_none()
                                || current.active_turn_id() != turn_id
                                || !runtime.driver.same_control(&owner)
                                || waku.cancel_drains.contains_key(&session_id)
                            {
                                return None;
                            }
                            Some(send(&runtime.driver, configuration))
                        }).ok().flatten();
                        if let Some(retry) = retry {
                            delivered = cx.background_executor().spawn(async move {
                                wait_for_prompt_ack(retry)
                            }).await;
                            eprintln!("submission delivery outcome={}", if delivered.is_ok() { "replayed" } else { "replay_unconfirmed" });
                        }
                    }
                    let _ = waku.update(cx, |waku, cx| {
                        if !waku
                            .runtimes
                            .get(&session_id)
                            .is_some_and(|runtime| runtime.driver.same_control(&owner))
                        {
                            return;
                        }
                        let current_turn = waku
                            .state
                            .sessions
                            .iter()
                            .find(|s| s.id == session_id)
                            .is_some_and(|session| session.active_turn_id() == turn_id);
                        match delivered {
                            Ok(()) => {
                                if !hidden
                                    && waku.state.unseen_completions.get(&session_id).copied()
                                        == unread_at_send
                                {
                                    waku.clear_task_unread(session_id, cx);
                                }
                                let desired = waku
                                    .state
                                    .sessions
                                    .iter()
                                    .find(|s| s.id == session_id)
                                    .map(|session| waku.prompt_configuration(session));
                                if sent_configuration != desired
                                    && let Some(runtime) = waku.runtimes.get_mut(&session_id)
                                {
                                    runtime.options_deferred = true;
                                }
                                if current_turn {
                                    if auto_resume {
                                        waku.note_runtime_resumed(session_id);
                                    }
                                    waku.watch_unstarted_turn(session_id, turn_id, cx);
                                }
                            }
                            Err(error) if current_turn => {
                                let refused = error
                                    .downcast_ref::<waku_client::RpcError>()
                                    .is_some_and(|rpc| {
                                        rpc.code
                                            == Some(
                                                waku_client::RpcErrorCode::ConfigurationRejected,
                                            )
                                    });
                                if refused && let Some(turn_id) = turn_id {
                                    if submission.from_durable_queue {
                                        if let Some(session) = waku.state.session_mut(session_id) {
                                            session.unwind_unstarted_turn(turn_id);
                                            session.status = SessionStatus::Idle;
                                        }
                                        waku.park_unconfirmed_follow_up(session_id, submission);
                                        waku.show_toast(error.to_string());
                                        waku.refresh_runtime_submission_indicator(session_id, cx);
                                    } else {
                                        if let Some(session) = waku.state.session_mut(session_id) {
                                            session.unwind_unstarted_turn(turn_id);
                                            session.status = SessionStatus::Idle;
                                            let project_id = session.project_id;
                                            if session.incognito {
                                                waku.restore_composer_submission(session_id, submission, cx);
                                            } else {
                                                waku.recover_runtime_submissions(
                                                    session_id,
                                                    project_id,
                                                    VecDeque::from([submission]),
                                                    cx,
                                                );
                                            }
                                            waku.show_toast(format!("Could not send this message: {error}. Your message was kept."));
                                            waku.refresh_runtime_submission_indicator(session_id, cx);
                                        }
                                    }
                                } else if let Some(runtime) = waku.runtimes.get_mut(&session_id) {
                                    runtime.pending_events.push_back(DriverEvent::Error(format!(
                                        "Could not confirm prompt delivery: {error}"
                                    )));
                                    signal_event_pump(&waku.event_wake_tx);
                                    waku.watch_unstarted_turn(session_id, turn_id, cx);
                                }
                            }
                            Err(_) => {}
                        }
                        if waku
                            .runtimes
                            .get(&session_id)
                            .is_some_and(|runtime| runtime.options_deferred)
                            && waku
                                .state
                                .sessions
                                .iter()
                                .any(|s| s.id == session_id && !s.status.is_busy())
                        {
                            waku.apply_session_options(session_id, cx);
                        }
                    });
                })
                .detach();
            }
            Err(error) => {
                // The sandbox sign-in gate: the provider's shared guest
                // home holds no credentials, so the turn never reached a
                // provider. Unwind it like a preparation failure, park the
                // submission, and open the sign-in tab — its exit resubmits.
                let needs_sandbox_sign_in = self.runtimes.get(&session_id).is_some_and(|runtime| {
                    matches!(
                        runtime.sandbox_setup,
                        Some(crate::model::SandboxSetupStatus::NeedsAuth)
                    )
                });
                if needs_sandbox_sign_in {
                    let previous_kinds = if selected {
                        self.transcript_row_kinds.borrow().clone()
                    } else {
                        Vec::new()
                    };
                    if let Some(session) = self.state.session_mut(session_id)
                        && session.status == SessionStatus::Connecting
                    {
                        if let Some(turn_id) = session.active_turn_id() {
                            session.unwind_unstarted_turn(turn_id);
                        }
                        session.status = SessionStatus::Idle;
                    }
                    if let Some(runtime) = self.runtimes.get_mut(&session_id) {
                        runtime.sandbox_setup = None;
                    }
                    if selected
                        && self
                            .transcript_anchor
                            .get()
                            .is_some_and(|anchor| anchor.session_id == session_id)
                    {
                        self.transcript_anchor.set(None);
                        self.transcript_anchor_following.set(false);
                    }
                    if selected {
                        self.splice_transcript_rows_after_visibility_change(&previous_kinds);
                    }
                    self.sandbox_pending_submissions
                        .insert(session_id, submission);
                    self.open_sandbox_sign_in(session_id, cx);
                    self.submission_preparations.remove(&session_id);
                    self.submission_stages.remove(&session_id);
                    self.drain_pending_workspace_cleanups(cx);
                    cx.notify();
                    return;
                }
                failed_to_start = true;
                eprintln!("task {session_id}: agent startup failed before prompt dispatch");
                let message = tr!("errors.start_agent", error = error);
                if submission.from_durable_queue {
                    if let Some(session) = self.state.session_mut(session_id) {
                        if let Some(turn_id) = session.active_turn_id() {
                            session.unwind_unstarted_turn(turn_id);
                        }
                        session.status = SessionStatus::Failed;
                    }
                    self.park_unconfirmed_follow_up(session_id, submission);
                    self.show_toast(message);
                    self.submission_preparations.remove(&session_id);
                    self.submission_stages.remove(&session_id);
                    self.drain_pending_workspace_cleanups(cx);
                    self.refresh_runtime_submission_indicator(session_id, cx);
                    return;
                }
                if self.duo.session_id() == Some(session_id) {
                    self.restore_duo_submission(&submission, cx);
                    self.record_duo_error(message.clone(), cx);
                }
                if let Some(session) = self.state.session_mut(session_id) {
                    session.status = SessionStatus::Failed;
                    session.push_notice_message(
                        MessageRole::Assistant,
                        message,
                        TranscriptNotice::Status {
                            kind: TranscriptNoticeStatus::StartFailed,
                        },
                    );
                }
                self.finish_active_turn_with_analytics(
                    session_id,
                    TurnStatus::Failed,
                    crate::analytics::TurnOutcome::StartFailed,
                );
            }
        }
        // From this point onward `cancel_turn` has either a live driver to
        // cancel or a settled startup failure. The next frame must therefore
        // show Stop (or Send after failure), never the preparation spinner.
        self.submission_preparations.remove(&session_id);
        self.submission_stages.remove(&session_id);
        self.drain_pending_workspace_cleanups(cx);
        if failed_to_start {
            self.capture_latest_turn_checkpoint_for(session_id);
            self.start_pending_checkpoint_captures(cx);
        }
        cx.notify();
        // Persist on the next frame boundary. Saving is intentionally after
        // the spinner-to-Stop paint: SQLite or blob externalization must not
        // hold the final preparation frame motionless.
        cx.spawn(async move |waku, cx| {
            cx.background_executor().timer(STREAM_FRAME_INTERVAL).await;
            let _ = waku.update(cx, |waku, _| waku.save());
        })
        .detach();
    }

    pub(super) fn collect_runtime_events(runtime: &mut SessionRuntime, limit: usize) {
        for batch in runtime.events.try_iter().take(limit) {
            runtime.pending_events.push_back(batch.event);
            if let Some(cursor) = batch.cursor {
                runtime
                    .pending_events
                    .push_back(DriverEvent::RuntimeEventCursorAdvanced(cursor));
            }
        }
    }

    pub(super) fn task_detail_visible(&self, session_id: Uuid) -> bool {
        if let Some(rushed) = self.big_picture.rush_session_id() {
            return session_id == rushed;
        }
        if self.big_picture_open() {
            return self.big_picture_card_visible(session_id);
        }
        if self.settings_page.is_some() {
            return false;
        }
        self.visible_side_chat_id() == Some(session_id)
            || (self.main_screen(self.live_deliverable_page().is_some())
                == render::MainScreen::Session
                && (self.state.selected_session == Some(session_id)
                    || self.summon_card_employees().contains(&session_id)))
    }

    /// Retained visits receive data without becoming visible render surfaces.
    pub(super) fn task_detail_interested(&self, session_id: Uuid) -> bool {
        self.task_detail_visible(session_id) || self.viewed_transcripts.contains(&session_id)
    }

    pub(super) fn sync_task_views(&self) {
        for (id, runtime) in &self.runtimes {
            runtime
                .driver
                .set_detail_visible(self.task_detail_interested(*id));
        }
    }

    pub(super) fn drain_event_pump(&mut self, cx: &mut Context<Self>) -> EventPumpSchedule {
        self.sync_task_views();
        // `|` on purpose: a busy provider must not starve the other result
        // queues just because its own drain reported a change first.
        // Recovery reports drain first: they are the cause of the RuntimeLost
        // driver events in the same batch, and must open their episode before
        // resume counting runs.
        if self.drain_daemon_recovery_events(cx)
            | self.drain_daemon_status_events(cx)
            | self.drain_driver_events(cx)
            | self.drain_provider_probe_events()
            | self.drain_provider_version_events()
            | self.drain_provider_detection_events()
            | self.drain_computer_permission_events()
            | self.drain_integration_events()
            | self.drain_plan_usage_events()
            | self.drain_reset_credit_events()
            | self.drain_agy_poll_events()
            | self.drain_sidebar_intents(cx)
            | self.drain_task_state_sync_events(cx)
            | self.drain_daemon_settings_events(cx)
            | self.drain_friends_events(cx)
            | self.drain_pairing_events(cx)
            | self.drain_discovery_events(cx)
            | self.drain_automations_events(cx)
            | self.drain_boss_events(cx)
            | self.drain_task_terminal_events(cx)
            | self.drain_wireframe_events(cx)
            | self.drain_wireframe_comment_events(cx)
            | self.drain_boss_browse_events(cx)
            | self.drain_speech_events(cx)
            | self.drain_voice_gate_events(cx)
            | self.drain_voice_scratchpad_events(cx)
            | self.drain_press_to_talk_events(cx)
            | self.drain_review_events(cx)
            | self.drain_friend_session_closed_events(cx)
            | self.drain_status_marker_events(cx)
            | self.drain_title_quality_events(cx)
            | self.drain_action_prediction_events(cx)
            | self.drain_inbox_suggestion_events(cx)
        {
            cx.notify();
        }
        // Employee rows parked on their avatar raster reveal on the
        // letter fallback once the wait outlives the render — the timed
        // pump edge is their only wake, so an expiry repaints like a
        // drain.
        if self.expire_sidebar_employee_avatar_waits(Instant::now()) {
            cx.notify();
        }
        if std::mem::take(&mut self.workspace_queries_stale) {
            self.invalidate_workspace_queries(cx);
        }
        if std::mem::take(&mut self.composer_sources_stale) {
            self.refresh_composer_sources(cx);
        }
        self.maybe_refresh_background_work(cx);
        if let Some(session_id) = self.state.selected_session {
            self.drain_pending_status_marker_turns(session_id, cx);
            self.drain_pending_action_prediction_turns(session_id, cx);
        }
        // A finished turn asks for a checkpoint from a handler with no
        // `Context`; this is where that `git` work leaves the UI thread.
        self.start_pending_checkpoint_captures(cx);
        // Settling turns and drained detached work are also what archived
        // worktree cleanups wait on; re-check them on the same tick.
        self.drain_pending_workspace_cleanups(cx);

        if self
            .daemon_recovery_episode
            .as_ref()
            .is_some_and(|episode| episode.flush_at <= Instant::now())
        {
            self.flush_daemon_recovery_report(cx);
        }

        if self.runtimes.values().any(|runtime| {
            !runtime.events.is_empty()
                || !runtime.pending_events.is_empty()
                || runtime.stream_remeasure_pending
        }) {
            EventPumpSchedule::StreamFrame
        } else if let Some(delay) = self.next_timed_pump_delay() {
            EventPumpSchedule::BackgroundOutput(delay)
        } else {
            EventPumpSchedule::Idle
        }
    }

    pub(super) fn drain_provider_probe_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok((key, probe)) = self.provider_probe_events.try_recv() {
            if self.daemons.supervisor(key).is_none() {
                continue;
            }
            self.provider_model_discoveries_pending
                .remove(&(key, probe.provider));
            let daemon_probes = self.probes.entry(key).or_default();
            if let Some(existing) = daemon_probes
                .iter_mut()
                .find(|existing| existing.provider == probe.provider)
            {
                *existing = probe;
            } else {
                daemon_probes.push(probe);
            }
            changed = true;
        }
        changed
    }

    pub(super) fn drain_computer_permission_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.computer_permission_events.try_recv() {
            self.computer_permission_request_pending = false;
            match result {
                Ok(permissions) => self.computer_permissions = permissions,
                Err(error) => self.show_toast(error),
            }
            changed = true;
        }
        changed
    }

    /// Integration commands and the page's catalog fetch land on one channel:
    /// any answer clears the pending marks, an error toasts, and a refreshed
    /// snapshot list replaces the pane's catalog.
    pub(super) fn drain_integration_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.integration_snapshots_events.try_recv() {
            self.integration_commands_pending.clear();
            match result {
                Ok(snapshots) => self.integration_snapshots = Some(snapshots),
                Err(error) => self.show_toast(error),
            }
            changed = true;
        }
        changed
    }

    pub(super) fn drain_driver_events(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sync_voice_briefing_navigation() {
            if let Some(session_id) = self.state.selected_session {
                self.maybe_voice_brief(session_id, cx);
            }
            cx.notify();
        }
        // Bound both ingestion and application. A recovery replay can contain
        // thousands of events, and draining to empty would monopolize input.
        // Leave ample room for fast live streams (including their cursor
        // events); the time budget, not a token-sized quota, governs yielding.
        const EVENTS_PER_RUNTIME: usize = 1024;
        let deadline = Instant::now() + Duration::from_millis(4);
        if self.driver_event_round.is_empty() {
            self.driver_event_round
                .extend(self.runtimes.keys().copied());
            if let Some(selected) = self.state.selected_session {
                self.driver_event_round.retain(|id| *id != selected);
                if self.runtimes.contains_key(&selected) {
                    self.driver_event_round.push_front(selected);
                }
            }
        }
        let mut changed = false;
        let mut persisted_state_changed = false;
        let mut force_save = false;
        let mut selected_changed = false;
        let mut detail_released = false;
        while Instant::now() < deadline {
            let Some(session_id) = self.driver_event_round.pop_front() else {
                break;
            };
            let Some(mut runtime) = self.runtimes.remove(&session_id) else {
                continue;
            };
            let follow_up_remeasure = std::mem::take(&mut runtime.stream_remeasure_pending);
            if runtime.pending_events.is_empty() {
                Self::collect_runtime_events(&mut runtime, EVENTS_PER_RUNTIME);
            }
            let mut runtime_changed = false;
            let mut background_changed = false;
            let mut markdown_changed = false;
            let mut keep_runtime = true;
            while let Some(event) = runtime.pending_events.front() {
                // Output and its cursor are one persistence boundary. Finish
                // the cursor(s) of an applied batch even when its text used
                // the last of this pass's budget.
                if Instant::now() >= deadline
                    && !matches!(event, DriverEvent::RuntimeEventCursorAdvanced(_))
                {
                    break;
                }
                let kind = stream_delta_kind(event);
                let event = if let Some(kind) = kind {
                    pop_stream_batch(
                        &mut runtime.pending_events,
                        kind,
                        &mut runtime.pending_reasoning_newlines,
                        EVENTS_PER_RUNTIME,
                    )
                } else {
                    runtime.pending_events.pop_front()
                };
                let Some(event) = event else {
                    break;
                };
                detail_released |=
                    matches!(event, DriverEvent::TaskViewSnapshot { detail: false, .. });
                let background_event = matches!(event, DriverEvent::BackgroundWork(_));
                let background_output_delta = matches!(
                    event,
                    DriverEvent::BackgroundWork(BackgroundWorkEvent::OutputDelta { .. })
                );
                force_save |= matches!(
                    event,
                    DriverEvent::TaskViewSnapshot { detail: false, .. }
                        | DriverEvent::Connected { .. }
                        | DriverEvent::AgentPresetSelected(_)
                        | DriverEvent::AutoTitleUpdated(_)
                        | DriverEvent::Permission { .. }
                        | DriverEvent::PromptSubmitted { .. }
                        | DriverEvent::SteerAccepted { .. }
                        | DriverEvent::SteerRejected { .. }
                        | DriverEvent::TurnFinished { .. }
                        | DriverEvent::TurnCancelled
                        | DriverEvent::Error(_)
                        | DriverEvent::RuntimeLost
                        | DriverEvent::ProcessExited
                );
                // Reasoning is markdown too (the live peek renders it), and
                // this flag is also what routes the pump onto the coalesced
                // `StreamFrame` cadence: without it a reasoning-only drain
                // reported Idle, so every fast thinking chunk woke the pump
                // for an immediate drain-and-notify — 40+ full re-renders a
                // second, sailing straight past the 120 ms commit floor.
                markdown_changed |= matches!(
                    event,
                    DriverEvent::TextItem(_)
                        | DriverEvent::TextDelta(_)
                        | DriverEvent::ReasoningDelta(_)
                );
                if background_output_delta {
                    // The registry batches log text into SharedString at 10Hz;
                    // repainting and saving for every provider chunk would
                    // turn a noisy command into UI-thread work.
                } else if background_event {
                    background_changed = true;
                } else {
                    runtime_changed = true;
                }
                keep_runtime &= self.handle_driver_event(session_id, &mut runtime, event, true, cx);
                if !keep_runtime {
                    break;
                }
            }
            runtime.stream_remeasure_pending = markdown_changed;
            if keep_runtime {
                self.runtimes.insert(session_id, runtime);
                if self.runtimes.get(&session_id).is_some_and(|runtime| {
                    runtime.options_deferred && runtime.options_in_flight.is_none()
                }) && self
                    .state
                    .sessions
                    .iter()
                    .any(|s| s.id == session_id && !s.status.is_busy())
                {
                    self.apply_session_options(session_id, cx);
                }
            } else {
                // Another client can already have started a successor. Drop
                // the old subscription and check now: its catalog update may
                // have arrived while the old handle still owned our status.
                drop(runtime);
                self.start_runtime_attachment(session_id, cx);
            }
            if self.deferred_steers.contains_key(&session_id) {
                self.retry_deferred_steers(session_id, cx);
            }
            changed |= runtime_changed || background_changed;
            persisted_state_changed |= runtime_changed;
            if self.state.selected_session == Some(session_id)
                && (runtime_changed || follow_up_remeasure)
            {
                selected_changed = true;
            }
        }

        if !self.pending_queue_drains.is_empty() {
            let drains = std::mem::take(&mut self.pending_queue_drains);
            for session_id in drains {
                if self.ending_checkpoint_pending(session_id) {
                    self.defer_queue_drain(session_id);
                } else {
                    self.drain_queued_message(session_id, cx);
                }
            }
            changed = true;
        }

        if persisted_state_changed {
            self.stream_state_dirty = true;
        }
        if selected_changed {
            self.remeasure_transcript_tail();
        }
        if self.stream_state_dirty
            && (force_save || self.last_stream_save.elapsed() >= STREAM_SAVE_INTERVAL)
        {
            self.save_with_app_files(false);
        }
        if detail_released {
            // Wait for the daemon's ordered hide snapshot before releasing data:
            // detail events queued before the interest change still need a target.
            self.trim_resident_transcripts();
        }
        changed || selected_changed
    }
}

fn daemon_status_change_repaints_sidebar(
    key: waku_client::DaemonKey,
    local_status: waku_client::DaemonStatus,
    status: waku_client::DaemonStatus,
    remote_hosts_seen_online: &HashSet<Uuid>,
) -> bool {
    match key {
        waku_client::DaemonKey::Local => local_status != status,
        waku_client::DaemonKey::Remote(host) => remote_hosts_seen_online.contains(&host),
    }
}

#[cfg(test)]
mod daemon_status_sidebar_tests {
    use super::daemon_status_change_repaints_sidebar;
    use std::collections::HashSet;
    use uuid::Uuid;

    #[test]
    fn remote_disconnect_repaints_seen_host_but_not_first_connect_visibility() {
        let host = Uuid::from_u128(7);
        let remote = waku_client::DaemonKey::Remote(host);
        let seen = HashSet::from([host]);

        assert!(daemon_status_change_repaints_sidebar(
            remote,
            waku_client::DaemonStatus::Connected,
            waku_client::DaemonStatus::Unreachable,
            &seen,
        ));
        assert!(!daemon_status_change_repaints_sidebar(
            remote,
            waku_client::DaemonStatus::Connected,
            waku_client::DaemonStatus::Unreachable,
            &HashSet::new(),
        ));
        assert!(!daemon_status_change_repaints_sidebar(
            waku_client::DaemonKey::Local,
            waku_client::DaemonStatus::Connected,
            waku_client::DaemonStatus::Connected,
            &seen,
        ));
    }
}

#[cfg(test)]
mod response_fork_title_tests {
    use super::next_response_fork_title;

    #[test]
    fn response_fork_titles_advance_one_numbered_sequence() {
        assert_eq!(
            next_response_fork_title("Fix the bug", ["Fix the bug"]),
            "Fix the bug (2)"
        );
        assert_eq!(
            next_response_fork_title(
                "Fix the bug",
                ["Fix the bug", "Fix the bug (2)", "Fix the bug (4)"]
            ),
            "Fix the bug (5)"
        );
        assert_eq!(
            next_response_fork_title("Fix the bug (2)", ["Fix the bug", "Fix the bug (2)"]),
            "Fix the bug (3)"
        );
        assert_eq!(
            next_response_fork_title("Plan (2026)", ["Plan (2026)"]),
            "Plan (2026) (2)"
        );
    }
}

#[cfg(test)]
mod version_tests {
    use crate::model::parse_cli_version;

    #[test]
    fn parses_common_cli_version_banners() {
        assert_eq!(
            parse_cli_version("codex-cli 0.45.0\n"),
            Some("0.45.0".to_owned())
        );
        assert_eq!(
            parse_cli_version("2.1.24 (Claude Code)\n"),
            Some("2.1.24".to_owned())
        );
        assert_eq!(
            parse_cli_version("v1.3.0-beta.2"),
            Some("1.3.0-beta.2".to_owned())
        );
        assert_eq!(
            parse_cli_version("\nAmp CLI version 0.9.12\n"),
            Some("0.9.12".to_owned())
        );
        assert_eq!(parse_cli_version("not a version"), None);
        assert_eq!(parse_cli_version(""), None);
    }

    #[test]
    fn version_requires_a_dotted_number_not_a_bare_digit() {
        // "2024" alone or a hash must not read as a version.
        assert_eq!(parse_cli_version("build 2024 f3a9c1"), None);
        assert_eq!(
            parse_cli_version("cursor-agent 2025.09.12-4f8d8e2"),
            Some("2025.09.12-4f8d8e2".to_owned())
        );
    }
}

#[cfg(test)]
mod remote_retry_delay_tests {
    use super::remote_retry_delay;
    use std::time::Duration;

    fn ceiling(failures: u32) -> Duration {
        Duration::from_secs(
            5_u64
                .saturating_mul(1_u64 << failures.saturating_sub(1).min(6))
                .min(300),
        )
    }

    #[test]
    fn delay_stays_within_the_top_half_of_its_ceiling() {
        for failures in 0..=12 {
            for _ in 0..32 {
                let delay = remote_retry_delay(failures);
                let ceiling = ceiling(failures);
                let floor = Duration::from_secs(ceiling.as_secs() / 2);
                assert!(
                    delay >= floor && delay < ceiling,
                    "failures={failures} produced {delay:?} outside [{floor:?}, {ceiling:?})"
                );
            }
        }
    }

    #[test]
    fn delay_caps_at_five_minutes() {
        assert_eq!(ceiling(7), Duration::from_secs(300));
        for failures in 7..=40 {
            let delay = remote_retry_delay(failures);
            assert!(
                delay >= Duration::from_secs(150) && delay < Duration::from_secs(300),
                "failures={failures} produced {delay:?} outside the capped band"
            );
        }
    }

    #[test]
    fn delay_jitters_instead_of_lockstepping() {
        let delays: std::collections::HashSet<_> =
            (0..16).map(|_| remote_retry_delay(3).as_secs()).collect();
        assert!(delays.len() > 1, "jitter produced a single delay");
    }
}

#[cfg(test)]
mod computer_use_launch_tests {
    use super::*;
    use waku_protocol::{ClientMessage, ResponseOutcome, ResponsePayload, ServerMessage};

    #[test]
    fn attaching_a_window_capable_daemon_still_loads_saved_session_settings() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let mut stored = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        stored.runtime_mode = RuntimeMode::FullAccess;
        let session_id = stored.id;
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let mut hydrated = false;
            loop {
                let tungstenite::Message::Text(text) = socket.read().unwrap() else {
                    continue;
                };
                let mut attached = false;
                let reply = match serde_json::from_str(&text).unwrap() {
                    ClientMessage::Hello {
                        protocol_version, ..
                    } => ServerMessage::Hello {
                        protocol_version,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: false,
                        task_views_available: true,
                        transcript_windows_available: true,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                    },
                    ClientMessage::Request(request) => {
                        let payload = match request.command {
                            waku_protocol::Command::GetSettings => ResponsePayload::Settings {
                                settings: waku_client::DaemonSettings::default(),
                            },
                            waku_protocol::Command::ReadTranscriptWindow { request } => {
                                assert_eq!(request.session_id, session_id);
                                hydrated = true;
                                let mut task = stored.clone();
                                task.begin_turn("prompt");
                                let message = &task.messages[0];
                                ResponsePayload::TranscriptWindow {
                                    window: serde_json::from_value(serde_json::json!({
                                        "sessionId": session_id, "revision": 1,
                                        "sessionHeader": stored,
                                        "messageCount": 500, "entryCount": 500,
                                        "hasMoreBefore": true, "messageBase": 499,
                                        "entries": [{
                                            "seq": 499, "afterMessage": 499, "revision": 1,
                                            "data": {"kind": "message", "message": message, "payloads": []}
                                        }]
                                    })).unwrap(),
                                }
                            }
                            waku_protocol::Command::AttachSession => {
                                assert!(hydrated, "permissions must load before attaching");
                                attached = true;
                                ResponsePayload::SessionRuntime {
                                    runtime_id: None,
                                    supports_steer: false,
                                    supports_user_input_actions: false,
                                }
                            }
                            other => panic!("unexpected command: {other:?}"),
                        };
                        ServerMessage::Response {
                            request_id: request.request_id,
                            outcome: ResponseOutcome::Ok { payload },
                        }
                    }
                    other => panic!("unexpected client message: {other:?}"),
                };
                socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&reply).unwrap().into(),
                    ))
                    .unwrap();
                if attached {
                    break;
                }
            }
        });
        let daemon = waku_client::DaemonSupervisor::connect(&address, "test".into()).unwrap();
        let (event_wake, _events) = smol::channel::bounded(1);
        assert!(
            attach_driver(daemon, session_id, None, true, event_wake)
                .unwrap()
                .is_none()
        );
        server.join().unwrap();
    }

    #[test]
    fn desktop_launch_uses_host_computer_use_settings() {
        // The request snapshot may come from a different desktop or predate a
        // settings update. Exercise the real launch boundary and wire payload.
        for (requested, enabled, experiment, expected) in [
            (false, true, true, true),
            (true, false, true, false),
            (true, true, false, false),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                loop {
                    let tungstenite::Message::Text(text) = socket.read().unwrap() else {
                        continue;
                    };
                    let (reply, launched) = match serde_json::from_str(&text).unwrap() {
                        ClientMessage::Hello {
                            protocol_version, ..
                        } => (
                            ServerMessage::Hello {
                                protocol_version,
                                daemon_version: "test".into(),
                                daemon_commit: None,
                                agent_cli_available: false,
                                task_views_available: false,
                                transcript_windows_available: false,
                                landing_queue_available: false,
                                landing_receipts_available: false,
                            },
                            None,
                        ),
                        ClientMessage::Request(request) => {
                            let (payload, launched) = match request.command {
                                waku_protocol::Command::GetSettings => (
                                    ResponsePayload::Settings {
                                        settings: waku_client::DaemonSettings {
                                            computer_use_enabled: enabled,
                                            computer_use_experiment_enabled: experiment,
                                            ..Default::default()
                                        },
                                    },
                                    None,
                                ),
                                waku_protocol::Command::Start { options } => {
                                    // Stop before a provider or Computer Use helper
                                    // starts; only inspect the outbound request.
                                    (ResponsePayload::Ack, Some(options.computer_use_enabled))
                                }
                                other => panic!("unexpected command: {other:?}"),
                            };
                            (
                                ServerMessage::Response {
                                    request_id: request.request_id,
                                    outcome: ResponseOutcome::Ok { payload },
                                },
                                launched,
                            )
                        }
                        other => panic!("unexpected client message: {other:?}"),
                    };
                    socket
                        .send(tungstenite::Message::Text(
                            serde_json::to_string(&reply).unwrap().into(),
                        ))
                        .unwrap();
                    if let Some(launched) = launched {
                        return launched;
                    }
                }
            });
            let daemon = waku_client::DaemonSupervisor::connect(&address, "test".into()).unwrap();
            let (event_wake, _wake_events) = smol::channel::bounded(1);
            let request = DriverStartRequest {
                session_id: Uuid::new_v4(),
                provider: ProviderKind::Codex,
                binary: ProviderBinary::Resolved("controlled-provider".into()),
                options: DriverStartOptions {
                    binary: PathBuf::new(),
                    cwd: PathBuf::new(),
                    mode: RuntimeMode::FullAccess,
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: requested,
                    read_own_transcript: false,
                    provider_cursor: None,
                },
                event_wake,
                daemon,
            };
            let error = start_driver(request, PathBuf::from("controlled-workspace"), None)
                .err()
                .expect("the controlled peer does not start a provider");
            assert!(error.to_string().contains("invalid start response"));
            assert_eq!(server.join().unwrap(), expected);
        }
    }
}

#[cfg(test)]
mod task_view_checkpoint_tests {
    use super::*;

    #[test]
    fn hidden_task_view_cannot_prove_a_planning_turn_left_the_worktree_untouched() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.phase = Some(waku_protocol::routing::SessionPhase::Planning);
        let turn = session.begin_turn("plan");
        assert!(interrupted_planning_turn_has_no_file_changes(
            &session, turn, true
        ));
        assert!(!interrupted_planning_turn_has_no_file_changes(
            &session, turn, false
        ));
        session.detail_loaded = false;
        assert!(!interrupted_planning_turn_has_no_file_changes(
            &session, turn, true
        ));
    }
}

#[cfg(test)]
mod task_registration_tests {
    use super::*;
    use waku_protocol::{ClientMessage, Command, ResponseOutcome, ResponsePayload, ServerMessage};

    #[test]
    fn first_task_view_follows_acknowledged_registration() {
        for (provider, incognito, accept) in [
            (ProviderKind::Codex, false, true),
            (ProviderKind::Claude, true, true),
            (ProviderKind::Codex, false, false),
        ] {
            let project = Project::from_path(PathBuf::from("controlled-workspace"));
            let mut session = AgentSession::new(project.id, ProviderKind::Codex);
            session.incognito = incognito;
            session.begin_turn("First prompt");
            let session_id = session.id;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut registered = false;
                loop {
                    let tungstenite::Message::Text(text) = socket.read().unwrap() else {
                        continue;
                    };
                    let mut viewed = false;
                    let reply = match serde_json::from_str(&text).unwrap() {
                        ClientMessage::Hello {
                            protocol_version, ..
                        } => ServerMessage::Hello {
                            protocol_version,
                            daemon_version: "test".into(),
                            daemon_commit: None,
                            agent_cli_available: false,
                            task_views_available: true,
                            transcript_windows_available: false,
                            landing_queue_available: false,
                            landing_receipts_available: false,
                        },
                        ClientMessage::Request(request) => {
                            let payload = match request.command {
                                Command::GetSettings => ResponsePayload::Settings {
                                    settings: Default::default(),
                                },
                                Command::SaveTaskState { sessions, .. } => {
                                    assert_eq!(request.session_id, session_id);
                                    assert_eq!(sessions.len(), 1);
                                    assert_eq!(sessions[0].id, session_id);
                                    assert!(sessions[0].has_started());
                                    assert_eq!(sessions[0].provider, provider);
                                    assert_eq!(sessions[0].incognito, incognito);
                                    assert_eq!(
                                        sessions[0].model.as_deref(),
                                        Some("controlled-model")
                                    );
                                    registered = accept;
                                    if accept {
                                        ResponsePayload::TaskStateSaved { sessions }
                                    } else {
                                        viewed = true;
                                        ResponsePayload::TaskStateSaved {
                                            sessions: Vec::new(),
                                        }
                                    }
                                }
                                Command::Start { .. } => {
                                    assert!(
                                        registered,
                                        "provider started before task registration"
                                    );
                                    ResponsePayload::Started {
                                        supports_steer: false,
                                        supports_user_input_actions: false,
                                    }
                                }
                                Command::SetTaskView { .. } => {
                                    assert!(registered, "task view has no registered task");
                                    viewed = true;
                                    ResponsePayload::Ack
                                }
                                other => panic!("unexpected command: {other:?}"),
                            };
                            ServerMessage::Response {
                                request_id: request.request_id,
                                outcome: ResponseOutcome::Ok { payload },
                            }
                        }
                        other => panic!("unexpected client message: {other:?}"),
                    };
                    socket
                        .send(tungstenite::Message::Text(
                            serde_json::to_string(&reply).unwrap().into(),
                        ))
                        .unwrap();
                    if viewed {
                        return;
                    }
                }
            });
            let daemon = waku_client::DaemonSupervisor::connect(&address, "test".into()).unwrap();
            let (event_wake, _) = smol::channel::bounded(1);
            let request = DriverStartRequest {
                session_id,
                provider,
                binary: ProviderBinary::Resolved("controlled-provider".into()),
                options: DriverStartOptions {
                    binary: PathBuf::new(),
                    cwd: PathBuf::new(),
                    mode: RuntimeMode::FullAccess,
                    model: Some("controlled-model".into()),
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    read_own_transcript: false,
                    provider_cursor: None,
                },
                event_wake,
                daemon,
            };
            let result = start_driver(request, project.path.clone(), Some((project, session)));
            server.join().unwrap();
            if accept {
                result.unwrap().handle.close();
            } else {
                let error = result
                    .err()
                    .expect("a refused registration must prevent startup");
                assert!(error.to_string().contains("did not register the task"));
            }
        }
    }
}

#[cfg(test)]
mod workspace_recovery_tests {
    use super::*;
    use waku_protocol::{ClientMessage, ResponseOutcome, ResponsePayload, ServerMessage};

    #[test]
    fn preparation_notice_keeps_the_cause_without_exposing_remote_credentials() {
        let error = anyhow::anyhow!("Goddard daemon is disconnected")
            .context("creating worktree for https://user:example@example.org/repo");
        let notice = workspace_preparation_notice(&error);
        assert!(notice.contains("Goddard daemon is disconnected"));
        assert!(!notice.contains("user:example"));
    }

    #[test]
    fn follow_up_without_an_assignment_never_requests_a_new_checkout() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let session_id = Uuid::new_v4();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            loop {
                let tungstenite::Message::Text(text) = socket.read().unwrap() else {
                    continue;
                };
                let mut done = false;
                let response = match serde_json::from_str::<ClientMessage>(&text).unwrap() {
                    ClientMessage::Hello {
                        protocol_version, ..
                    } => ServerMessage::Hello {
                        protocol_version,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: false,
                        task_views_available: true,
                        transcript_windows_available: false,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                    },
                    ClientMessage::Request(request) => {
                        assert!(
                            matches!(request.command,
                            waku_client::Command::Workspace {
                                operation: waku_client::WorkspaceOperation::RecoverTaskWorkspace {
                                    session_id: id, path: None, restore: false,
                                }
                            } if id == session_id),
                            "unexpected side effect: {:?}",
                            request.command
                        );
                        done = true;
                        ServerMessage::Response {
                            request_id: request.request_id,
                            outcome: ResponseOutcome::Ok {
                                payload: ResponsePayload::Workspace {
                                    result: waku_client::WorkspaceResult::TaskWorkspace {
                                        workspace: None,
                                    },
                                },
                            },
                        }
                    }
                    other => panic!("unexpected message: {other:?}"),
                };
                socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&response).unwrap().into(),
                    ))
                    .unwrap();
                if done {
                    return;
                }
            }
        });
        let client = waku_client::DaemonClient::connect(&address, "test".into()).unwrap();
        let result = prepare_submission(
            waku_client::WorkspaceClient::new(client),
            Project::from_path("/repo".into()),
            SessionWorkspace::NewWorktree { base_branch: None },
            false,
            None,
            None,
            None,
            session_id,
            2,
            0,
            false,
            Vec::new(),
            false,
            None,
        );
        server.join().unwrap();
        assert!(
            result
                .err()
                .unwrap()
                .downcast_ref::<WorkspaceRecoveryRequired>()
                .is_some()
        );
    }
}

#[cfg(test)]
mod duo_preparation_tests {
    use super::*;
    use waku_protocol::{
        ClientMessage, Command, ResponseOutcome, ResponsePayload, ServerMessage,
        WorkspaceOperation, WorkspaceResult,
    };

    #[test]
    fn duo_submission_uses_managed_workspace_without_projectless_restoration() {
        // Exercise the actual preparation and RPC path; only the daemon's
        // filesystem boundary is replaced. Ordinary projectless restore
        // must remain enabled while Duo bypasses that storage lifecycle.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let daemon = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let mut operations = Vec::new();
            while let Ok(tungstenite::Message::Text(text)) = socket.read() {
                let response = match serde_json::from_str::<ClientMessage>(&text).unwrap() {
                    ClientMessage::Hello { .. } => ServerMessage::Hello {
                        protocol_version: waku_protocol::PROTOCOL_VERSION,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: false,
                        task_views_available: false,
                        transcript_windows_available: false,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                    },
                    ClientMessage::Request(request) => {
                        let Command::Workspace { operation } = request.command else {
                            panic!("unexpected command");
                        };
                        let result = match &operation {
                            WorkspaceOperation::RestoreProjectlessWorkspace { .. } => {
                                WorkspaceResult::Bool { value: false }
                            }
                            WorkspaceOperation::CaptureTurnStart { .. } => WorkspaceResult::Ack,
                            _ => panic!("unexpected operation: {operation:?}"),
                        };
                        operations.push(operation);
                        ServerMessage::Response {
                            request_id: request.request_id,
                            outcome: ResponseOutcome::Ok {
                                payload: ResponsePayload::Workspace { result },
                            },
                        }
                    }
                    _ => break,
                };
                socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&response).unwrap().into(),
                    ))
                    .unwrap();
            }
            operations
        });
        let client = waku_client::DaemonClient::connect(&address, "test".into()).unwrap();
        let mut duo = Project::from_path(std::env::temp_dir().join("boss/workspace/duo"));
        duo.kind = Some(waku_protocol::model::ProjectKind::Duo);
        assert!(duo.is_projectless());
        assert!(!duo.has_projectless_workspace());
        let projectless = Project::from_path(
            crate::projectless::workspace_root()
                .unwrap()
                .join("ordinary-chat"),
        );
        assert!(projectless.has_projectless_workspace());
        for project in [&duo, &projectless] {
            let prepared = prepare_submission(
                waku_client::WorkspaceClient::new(client.clone()),
                project.clone(),
                SessionWorkspace::default(),
                false,
                None,
                None,
                None,
                Uuid::new_v4(),
                1,
                0,
                false,
                Vec::new(),
                true,
                None,
            )
            .unwrap();
            assert!(prepared.checkpoint_warning.is_none());
        }
        client.force_disconnect();
        let operations = daemon.join().unwrap();
        assert_eq!(operations.len(), 3);
        assert!(
            matches!(&operations[0], WorkspaceOperation::CaptureTurnStart { cwd, .. } if cwd == &duo.path)
        );
        assert!(
            matches!(&operations[1], WorkspaceOperation::RestoreProjectlessWorkspace { path } if path == &projectless.path)
        );
        assert!(
            matches!(&operations[2], WorkspaceOperation::CaptureTurnStart { cwd, .. } if cwd == &projectless.path)
        );
    }
}
