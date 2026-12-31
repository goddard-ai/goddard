//! ACP sessions for Antigravity, Cursor, Devin, Goose, Droid, Fx, Grok and Kimi, owned by the stable host.
//!
//! Admission creates or restores a native session. Controllers reattaching to a
//! live host use its journal without repeating either operation.
//! Native responder delivery has no consumption acknowledgement in ACP v1.

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    CancelNotification, ClientCapabilities, ContentBlock, HttpHeader, Implementation,
    InitializeRequest, LoadSessionRequest, McpServer, McpServerHttp, McpServerStdio,
    NewSessionRequest, NewSessionResponse, PromptRequest, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, ResumeSessionRequest,
    SelectedPermissionOutcome, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOptions, SessionNotification, SetSessionConfigOptionRequest,
    SetSessionModeRequest, StopReason, TextContent,
};
use agent_client_protocol::{
    AcpAgent, AcpAgentConfig, Agent, Client, ConnectTo, ConnectionTo, Handled, Responder,
    UntypedMessage,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc::SyncSender,
};
use std::time::Duration;
use uuid::Uuid;
use waku_runtime::adapter::*;
use waku_runtime::contract::{
    ActivationBoundary, AgentIngress, CanonicalAction, ProviderEvent, RequestClass,
    RequestedConfig, TerminateReason, agent_ingress_env,
};

/// Trusted executable selection belongs to the pinned runtime, not admission data.
#[derive(Clone)]
pub struct AcpFactory {
    provider: &'static str,
    binary: PathBuf,
    bridge: Option<PathBuf>,
}
/// Existing callers construct the Devin adapter with DevinFactory::new.
pub type DevinFactory = AcpFactory;

impl AcpFactory {
    pub fn new(binary: PathBuf) -> Self {
        Self {
            provider: "devin",
            binary,
            bridge: None,
        }
    }
    pub fn muse(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "muse",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn open_code(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "openCode",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn deep_seek(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "deepSeek",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn copilot(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "copilot",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn pi(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "pi",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn oh_my_pi(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "ohMyPi",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn amp(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "amp",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn claude(binary: PathBuf, bridge: PathBuf) -> Self {
        Self {
            provider: "claude",
            binary,
            bridge: Some(bridge),
        }
    }
    pub fn kimi(binary: PathBuf) -> Self {
        Self {
            provider: "kimi",
            binary,
            bridge: None,
        }
    }
    pub fn antigravity(binary: PathBuf) -> Self {
        Self {
            provider: "antigravity",
            binary,
            bridge: None,
        }
    }
    pub fn cursor(binary: PathBuf) -> Self {
        Self {
            provider: "cursor",
            binary,
            bridge: None,
        }
    }
    pub fn grok(binary: PathBuf) -> Self {
        Self {
            provider: "grok",
            binary,
            bridge: None,
        }
    }
    pub fn fx(binary: PathBuf) -> Self {
        Self {
            provider: "fx",
            binary,
            bridge: None,
        }
    }
    pub fn droid(binary: PathBuf) -> Self {
        Self {
            provider: "droid",
            binary,
            bridge: None,
        }
    }
    pub fn goose(binary: PathBuf) -> Self {
        Self {
            provider: "goose",
            binary,
            bridge: None,
        }
    }
}

/// No resume cursor or mutable daemon callback destination is accepted.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Launch {
    cwd: PathBuf,
    /// Session-scoped CLI ingress the controller provisioned — env pairs
    /// and the pinned helper directory applied to the spawned child after
    /// the inherited-credential scrub.
    #[serde(default)]
    agent: Option<AgentIngress>,
}

struct PromptSteer {
    delivery: Uuid,
    // Agent submissions settle through the daemon's ingress ledger.
    // Only user submissions need a separate journal event.
    user_hidden: Option<bool>,
    registered: SyncSender<bool>,
}
enum Command {
    Prompt {
        turn_id: Uuid,
        delivery_id: Uuid,
        text: String,
        compact: bool,
        steer: Option<PromptSteer>,
    },
    InputAnswer {
        id: String,
        response: Value,
    },
    Configure {
        revision: u64,
        target: RequestedConfig,
    },
    Cancel(Uuid),
    Answer {
        id: String,
        option: String,
    },
}
struct Turn {
    id: Uuid,
    delivery: Uuid,
    started: bool,
    pending_prompts: Vec<Uuid>,
    steered: bool,
    wire_failure: Option<String>,
    clean_reply: Option<Value>,
    produced_content: bool,
    grok_stop: Option<String>,
    cancel_requested: bool,
}
struct State {
    turn: Option<Turn>,
    permissions: HashMap<String, (Responder<RequestPermissionResponse>, Vec<String>)>,
    inputs: HashMap<String, (Responder<Value>, InputFormat)>,
    native_session: Option<String>,
    config: Vec<SessionConfigOption>,
    revision: u64,
    configuring: bool,
}
struct Bridge {
    mcp: Option<Vec<u8>>,
    subagents: Option<String>,
    executable: PathBuf,
    mode: String,
    resume: Option<String>,
    resume_detail: Option<String>,
    preset: Option<String>,
    fast: bool,
}
struct Shared {
    mcp_servers: Vec<McpServer>,
    resume_session: Option<String>,
    bridge: Option<Bridge>,
    access_mode: Option<String>,
    provider: &'static str,
    state: Mutex<State>,
    sink: Mutex<Option<SyncSender<ProviderEvent>>>,
    stop: smol::channel::Sender<()>,
    commands: smol::channel::Sender<Command>,
    live: AtomicBool,
    stopping: AtomicBool,
    overflow: AtomicBool,
    ended: AtomicBool,
    owned_pid: AtomicU32,
}
impl Shared {
    // Every event is emitted under the state lease, so callbacks cannot reorder
    // acceptance, deltas and settlement. Never block the SDK's response pump.
    fn emit(&self, event: ProviderEvent) {
        if self.overflow.load(Ordering::Acquire) {
            return;
        }
        let sink = self.sink.lock().unwrap();
        if sink
            .as_ref()
            .is_none_or(|sink| sink.try_send(event).is_err())
        {
            self.overflow.store(true, Ordering::Release);
            self.live.store(false, Ordering::Release);
            self.commands.close();
            let _ = self.stop.try_send(());
        }
    }
    // The extension can settle a turn before its typed response. Taking
    // the same pending turn here fences the later callback by delivery ID.
    fn grok_notice(&self, method: &str, params: &Value) {
        let mut state = self.state.lock().unwrap();
        if state.native_session.is_none()
            || params.get("sessionId").and_then(Value::as_str) != state.native_session.as_deref()
        {
            return;
        }
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let index = match params.get("promptId") {
            Some(id) => {
                let Some(index) = turn
                    .pending_prompts
                    .iter()
                    .position(|delivery| id == &format!("waku-{delivery}"))
                else {
                    return;
                };
                index
            }
            None => 0,
        };
        match method {
            "_x.ai/session/update"
                if params
                    .pointer("/update/sessionUpdate")
                    .and_then(Value::as_str)
                    == Some("turn_completed") =>
            {
                if let Some(cause) = params
                    .pointer("/update/stop_reason")
                    .and_then(Value::as_str)
                    .filter(|s| *s != "end_turn")
                {
                    turn.grok_stop = Some(cause.to_owned());
                }
            }
            "_x.ai/session/prompt_complete" => {
                turn.pending_prompts.remove(index);
                let reason = params
                    .get("stopReason")
                    .or_else(|| params.get("stop_reason"))
                    .and_then(Value::as_str);
                if !turn.pending_prompts.is_empty() {
                    match reason.unwrap_or("end_turn") {
                        "end_turn" => {
                            turn.clean_reply = Some(serde_json::json!({"stopReason":"end_turn"}))
                        }
                        "cancelled" => (),
                        cause => turn.grok_stop = Some(cause.to_owned()),
                    }
                    return;
                }
                self.started(&mut state);
                let turn = state.turn.take().unwrap();
                self.finish_grok(turn, reason);
                for (_, (responder, format)) in state.inputs.drain() {
                    let _ = responder.respond(format.cancel());
                }
                for (_, (responder, _)) in state.permissions.drain() {
                    let _ = responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ));
                }
            }
            _ => {}
        }
    }

    fn finish_grok(&self, turn: Turn, reason: Option<&str>) {
        let turn_id = turn.id;
        let result = match turn.grok_stop.as_deref().or(reason).unwrap_or("end_turn") {
            "cancelled" if turn.clean_reply.is_some() => turn.clean_reply.unwrap(),
            "cancelled" if turn.cancel_requested => {
                self.emit(ProviderEvent::TurnCancelled { turn_id });
                return;
            }
            "end_turn" => serde_json::json!({"stopReason":"end_turn"}),
            cause => serde_json::json!({
                "status":"failed",
                "nativeFailure":format!("Grok stopped: {cause}"),
            }),
        };
        self.emit(ProviderEvent::TurnCompleted { turn_id, result });
    }

    fn started(&self, state: &mut State) {
        if let Some(turn) = &mut state.turn
            && !turn.started
        {
            turn.started = true;
            self.emit(ProviderEvent::TurnStarted {
                turn_id: turn.id,
                delivery_id: turn.delivery,
            });
        }
    }
}

fn native_mcp(provider: &str) -> bool {
    matches!(
        provider,
        "cursor" | "devin" | "droid" | "fx" | "grok" | "kimi" | "goose"
    )
}

fn acp_http_servers(value: Value) -> Result<Vec<McpServer>, SpawnError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Proxy {
        servers: std::collections::BTreeMap<String, String>,
        token: String,
    }
    let invalid = || SpawnError("invalid ACP integration proxy".into());
    let proxy: Proxy = serde_json::from_value(value).map_err(|_| invalid())?;
    if proxy.token.is_empty() || proxy.token.chars().any(char::is_control) {
        return Err(invalid());
    }
    let mut result = Vec::new();
    for (id, url) in proxy.servers {
        let port = url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|v| v.strip_suffix(&format!("/mcp/{id}")))
            .and_then(|s| s.parse::<u16>().ok());
        if id.is_empty()
            || !id
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_'))
            || !port.is_some_and(|p| p > 0 && url == format!("http://127.0.0.1:{p}/mcp/{id}"))
        {
            return Err(invalid());
        }
        result.push(McpServer::Http(
            McpServerHttp::new(format!("goddard_{id}"), url).headers(vec![HttpHeader::new(
                "Authorization",
                format!("Bearer {}", proxy.token),
            )]),
        ));
    }
    Ok(result)
}

impl AdapterFactory for AcpFactory {
    fn spawn(&self, ctx: SessionContext) -> Result<Box<dyn AdapterHandle>, SpawnError> {
        if ctx.adapter != self.provider {
            return Err(SpawnError("ACP adapter does not match admission".into()));
        }
        let mut payload = ctx.launch;
        if self.provider != "devin" {
            // The controller asserts its selection. It must never cause the
            // pinned host to run a different executable from its registry.
            let selected = payload.as_object_mut().and_then(|obj| obj.remove("binary"));
            let canonical = selected
                .as_ref()
                .and_then(Value::as_str)
                .map(std::path::Path::new)
                .filter(|path| path.is_absolute())
                .and_then(|path| path.canonicalize().ok());
            if canonical.as_ref() != Some(&self.binary) {
                return Err(SpawnError(
                    "ACP binary does not match the runtime host".into(),
                ));
            }
        }
        let bridge = if let Some(executable) = self.bridge.as_ref() {
            let mode = payload
                .as_object_mut()
                .and_then(|obj| obj.remove("runtimeMode"));
            let Some(mode @ ("ask" | "autoAcceptEdits" | "auto" | "fullAccess")) =
                mode.as_ref().and_then(Value::as_str)
            else {
                return Err(SpawnError("missing bridge permission mode".into()));
            };
            if matches!(self.provider, "pi" | "ohMyPi" | "amp") && mode != "fullAccess" {
                return Err(SpawnError("provider requires Full Access".into()));
            }
            if !executable.is_absolute() || !executable.is_file() {
                return Err(SpawnError("missing Go provider bridge".into()));
            }
            let preset = if matches!(self.provider, "copilot" | "deepSeek" | "openCode") {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("agentPreset"))
                    .map(|value| {
                        value
                            .as_str()
                            .filter(|v| !v.trim().is_empty() && !v.contains('\0'))
                            .map(str::to_owned)
                            .ok_or_else(|| SpawnError("invalid agent preset".into()))
                    })
                    .transpose()?
            } else {
                None
            };
            let mut resume_detail = None;
            let resume = if self.provider == "muse" {
                if let Some(cursor) = payload
                    .as_object_mut()
                    .and_then(|o| o.remove("resumeSession"))
                {
                    let id = cursor
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| SpawnError("missing Muse session id".into()))?;
                    resume_detail = cursor
                        .get("viewCursor")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    Some(id.to_owned())
                } else {
                    None
                }
            } else if self.provider == "openCode" {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("resumeSessionId"))
                    .map(|value| {
                        value
                            .as_str()
                            .filter(|id| {
                                id.starts_with("ses_")
                                    && id.len() > 4
                                    && id.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
                                    })
                            })
                            .map(str::to_owned)
                            .ok_or_else(|| SpawnError("invalid OpenCode session".into()))
                    })
                    .transpose()?
            } else if matches!(self.provider, "claude" | "copilot" | "deepSeek") {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("resumeSessionId"))
                    .map(serde_json::from_value::<Uuid>)
                    .transpose()
                    .map_err(|_| SpawnError("invalid native resume session".into()))?
                    .map(|id| id.to_string())
            } else if self.provider == "amp" {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("resumeThreadId"))
                    .map(|v| {
                        v.as_str()
                            .filter(|id| id.starts_with("T-") && !id.contains(char::is_whitespace))
                            .map(str::to_owned)
                            .ok_or_else(|| SpawnError("invalid Amp thread".into()))
                    })
                    .transpose()?
            } else if let Some(cursor) = payload
                .as_object_mut()
                .and_then(|o| o.remove("resumeSession"))
            {
                let id = cursor
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| SpawnError("missing Pi session id".into()))?;
                let path = cursor
                    .get("sessionFile")
                    .and_then(Value::as_str)
                    .filter(|s| std::path::Path::new(s).is_absolute())
                    .ok_or_else(|| SpawnError("missing Pi session file".into()))?;
                resume_detail = Some(path.to_owned());
                Some(id.to_owned())
            } else {
                None
            };
            let fast = if self.provider == "amp" {
                match payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("serviceTier"))
                {
                    None => false,
                    Some(Value::String(tier)) if tier == "fast" => true,
                    _ => return Err(SpawnError("invalid Amp service tier".into())),
                }
            } else {
                false
            };
            let subagents = if matches!(self.provider, "claude" | "copilot" | "pi" | "openCode") {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("subagentChoices"))
                    .map(|value| {
                        let json = value.to_string();
                        if !value.is_object() || json.len() > 32768 {
                            return Err(SpawnError("invalid subagent choices".into()));
                        }
                        Ok(json)
                    })
                    .transpose()?
            } else {
                None
            };
            let mcp = if matches!(self.provider, "openCode" | "deepSeek") {
                payload
                    .as_object_mut()
                    .and_then(|obj| obj.remove("bridgeMcp"))
                    .map(|value| {
                        if !value.as_object().is_some_and(|m| !m.is_empty()) {
                            return Err(SpawnError("invalid bridge MCP configuration".into()));
                        }
                        let data = value.to_string().into_bytes();
                        if data.len() > 1024 * 1024 {
                            return Err(SpawnError("oversized bridge MCP configuration".into()));
                        }
                        Ok(data)
                    })
                    .transpose()?
            } else {
                None
            };
            Some(Bridge {
                mcp,
                subagents,
                preset,
                resume_detail,
                fast,
                executable: executable.clone(),
                mode: mode.to_owned(),
                resume,
            })
        } else {
            None
        };
        let access_mode = if self.provider == "droid" {
            let mode = payload
                .as_object_mut()
                .and_then(|obj| obj.remove("accessMode"));
            match mode.as_ref().and_then(Value::as_str) {
                Some(value @ ("normal" | "auto-low" | "auto-medium" | "auto-high")) => {
                    Some(value.to_owned())
                }
                _ => return Err(SpawnError("Droid requires an explicit access mode".into())),
            }
        } else if matches!(self.provider, "fx" | "antigravity") {
            let mode = payload
                .as_object_mut()
                .and_then(|obj| obj.remove("runtimeMode"));
            let native = match (self.provider, mode.as_ref().and_then(Value::as_str)) {
                ("fx", Some("ask")) => "ask",
                ("fx", Some("autoAcceptEdits" | "auto" | "fullAccess")) => "code",
                ("antigravity", Some("ask" | "fullAccess")) => "default",
                ("antigravity", Some("autoAcceptEdits")) => "accept-edits",
                ("antigravity", Some("auto")) => "auto",
                _ => {
                    return Err(SpawnError(
                        "ACP requires an explicit permission policy".into(),
                    ));
                }
            };
            Some(native.to_owned())
        } else {
            None
        };
        let resume_session = if bridge.is_none() {
            payload
                .as_object_mut()
                .and_then(|obj| obj.remove("resumeSessionId"))
                .map(|value| {
                    value
                        .as_str()
                        .filter(|id| !id.trim().is_empty() && !id.contains('\0'))
                        .map(str::to_owned)
                        .ok_or_else(|| SpawnError("invalid ACP session id".into()))
                })
                .transpose()?
        } else {
            None
        };
        let mut mcp_servers: Vec<McpServer> = if native_mcp(self.provider) {
            payload
                .as_object_mut()
                .and_then(|obj| obj.remove("stdioServers"))
                .map(|value| {
                    let specs: Vec<McpServerStdio> = serde_json::from_value(value)
                        .map_err(|_| SpawnError("invalid ACP stdio servers".into()))?;
                    if specs.iter().any(|s| {
                        s.name.strip_prefix("goddard_").is_none_or(str::is_empty)
                            || s.command.as_os_str().is_empty()
                    }) {
                        return Err(SpawnError("invalid ACP stdio server".into()));
                    }
                    Ok(specs.into_iter().map(McpServer::Stdio).collect())
                })
                .transpose()?
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if native_mcp(self.provider)
            && let Some(proxy) = payload
                .as_object_mut()
                .and_then(|obj| obj.remove("httpMcp"))
        {
            mcp_servers.extend(acp_http_servers(proxy)?);
        }
        let launch: Launch = serde_json::from_value(payload)
            .map_err(|_| SpawnError("invalid ACP launch; expected absolute cwd only".into()))?;
        if !self.binary.is_absolute()
            || self.binary.to_str().is_none()
            || !launch.cwd.is_absolute()
            || launch.cwd.to_str().is_none()
            || !launch.cwd.is_dir()
        {
            return Err(SpawnError(
                "ACP executable and existing cwd must be absolute".into(),
            ));
        }
        // Model/effort mapping must use the provider's advertised option values; do not
        // claim the provider activated a requested configuration by echoing it.
        if ctx
            .requested
            .provider
            .as_deref()
            .is_some_and(|p| p != self.provider)
            || !valid_provider_options(self.provider, &ctx.requested)
        {
            return Err(SpawnError(
                "ACP configuration requires matching provider and supported options".into(),
            ));
        }
        let (commands, rx) = smol::channel::bounded(8);
        let (stop, stop_rx) = smol::channel::bounded(1);
        let shared = Arc::new(Shared {
            mcp_servers,
            resume_session,
            bridge,
            access_mode,
            provider: self.provider,
            state: Mutex::new(State {
                turn: None,
                permissions: HashMap::new(),
                inputs: HashMap::new(),
                native_session: None,
                config: Vec::new(),
                revision: 0,
                configuring: false,
            }),
            sink: Mutex::new(Some(ctx.sink)),
            stop,
            commands: commands.clone(),
            live: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            owned_pid: AtomicU32::new(0),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let worker = shared.clone();
        let binary = self.binary.clone();
        std::thread::Builder::new().name(format!("runtime-{}-acp",self.provider)).spawn(move || {
            let result = smol::block_on(run_owned(binary, launch, ctx.requested, rx, stop_rx, worker.clone(), ready_tx));
            worker.live.store(false, Ordering::Release);
            let mut state = worker.state.lock().unwrap();
            state.permissions.clear();
            state.inputs.clear();
            state.turn.take();
            if let Err(_error) = result {
                // SDK errors may include captured stderr/credentials. Keep raw
                // provider diagnostics out of the public journal.
                worker.emit(ProviderEvent::ProviderFailed { detail: "ACP connection failed; pending delivery/outcome remains uncertain".into() });
            }
            drop(state);
            // An unobserved child exit must stay Stopping, including in the
            // host's disconnected-channel fallback. Retain its sender until
            // the controller explicitly reconciles the uncertain owner.
            if worker.stopping.load(Ordering::Acquire) && !worker.ended.load(Ordering::Acquire) { return; }
            // Reserve one final in-flight record after closing the SDK. Blocking
            // here cannot stall the original transport or grow event memory.
            // Drop the only sender afterward so the host also detects loss.
            if let Some(sink) = worker.sink.lock().unwrap().take() {
                let reason = if worker.overflow.load(Ordering::Acquire) {
                    TerminateReason::Backpressure
                } else if worker.stopping.load(Ordering::Acquire) && worker.ended.load(Ordering::Acquire) {
                    TerminateReason::Requested
                } else {
                    TerminateReason::Interrupted { detail: "ACP connection lost; unresolved delivery and external work remain uncertain".into() }
                };
                let _ = sink.send(ProviderEvent::Terminated { reason });
            }
        }).map_err(|e| SpawnError(format!("cannot start ACP worker: {e}")))?;
        match ready_rx.recv_timeout(Duration::from_secs(30)) {
            Ok(()) if shared.live.load(Ordering::Acquire) => {
                Ok(Box::new(AcpHandle { commands, shared }))
            }
            _ => {
                shared.commands.close();
                let _ = shared.stop.try_send(());
                Err(SpawnError(
                    "ACP initialization failed or timed out; no recovery session was substituted"
                        .into(),
                ))
            }
        }
    }
}

struct AcpHandle {
    commands: smol::channel::Sender<Command>,
    shared: Arc<Shared>,
}
fn uncertain(detail: &str) -> DispatchOutcome {
    DispatchOutcome::Unknown {
        detail: detail.into(),
    }
}
impl AdapterHandle for AcpHandle {
    fn dispatch(&mut self, action: &CanonicalAction) -> DispatchOutcome {
        let refused = |detail: &str| DispatchOutcome::Rejected {
            code: format!("{}Unavailable", self.shared.provider),
            detail: detail.into(),
        };
        if !self.alive() {
            return refused("ACP transport is not live");
        }
        let mut state = self.shared.state.lock().unwrap();
        match action {
            CanonicalAction::Submit {
                turn_id,
                delivery_id,
                input,
            } => {
                let compact = self.shared.provider == "openCode"
                    && input == &serde_json::json!({"type":"compact"});
                let text = match input.as_str() {
                    Some(text) => text,
                    None if compact => "",
                    None => return refused("ACP input must be a text string"),
                };
                if text.len() > 256 * 1024 {
                    return refused("ACP text input exceeds bounded command intake");
                }
                if state.turn.is_some() || state.configuring {
                    return refused("ACP already has an unresolved turn");
                }
                state.turn = Some(Turn {
                    id: *turn_id,
                    delivery: *delivery_id,
                    started: false,
                    pending_prompts: vec![*delivery_id],
                    steered: false,
                    wire_failure: None,
                    clean_reply: None,
                    produced_content: false,
                    grok_stop: None,
                    cancel_requested: false,
                });
                if self
                    .commands
                    .try_send(Command::Prompt {
                        turn_id: *turn_id,
                        delivery_id: *delivery_id,
                        text: text.into(),
                        compact,
                        steer: None,
                    })
                    .is_err()
                {
                    state.turn = None;
                    return refused("ACP command intake closed or full before dispatch");
                }
                uncertain(
                    "queued on original ACP connection; provider acceptance requires turn evidence",
                )
            }
            CanonicalAction::Steer {
                turn_id,
                delivery_id,
                input,
            } => {
                let (message, user_hidden) = match (
                    input.as_str(),
                    input["message"].as_str(),
                    input["hidden"].as_bool(),
                ) {
                    (Some(message), _, _) => (message, None),
                    (_, Some(message), Some(hidden)) => (message, Some(hidden)),
                    _ => return refused("ACP steering requires text or a typed user message"),
                };
                let Some(turn) = state.turn.as_ref() else {
                    return refused("ACP turn already settled");
                };
                if !matches!(
                    self.shared.provider,
                    "devin"
                        | "goose"
                        | "cursor"
                        | "antigravity"
                        | "kimi"
                        | "grok"
                        | "amp"
                        | "claude"
                        | "pi"
                        | "ohMyPi"
                        | "deepSeek"
                        | "openCode"
                        | "copilot"
                        | "muse"
                ) || delivery_id.is_nil()
                    || message.len() > 256 * 1024
                    || turn.id != *turn_id
                    || !turn.started
                    || turn.cancel_requested
                {
                    return refused("ACP turn cannot accept steering");
                }
                let (registered, result) = std::sync::mpsc::sync_channel(1);
                if self
                    .commands
                    .try_send(Command::Prompt {
                        turn_id: *turn_id,
                        delivery_id: turn.delivery,
                        text: message.into(),
                        compact: false,
                        steer: Some(PromptSteer {
                            delivery: *delivery_id,
                            user_hidden,
                            registered,
                        }),
                    })
                    .is_err()
                {
                    return refused("ACP command intake closed or full before dispatch");
                }
                drop(state);
                match result.recv_timeout(Duration::from_secs(3)) {
                    Ok(true) => DispatchOutcome::Accepted,
                    Ok(false) => refused("ACP turn ended before steering"),
                    Err(_) => uncertain("ACP prompt registration unconfirmed"),
                }
            }
            CanonicalAction::ResolveRequest {
                request_id,
                resolution,
            } => {
                if resolution.to_string().len() > 256 * 1024 {
                    return refused("ACP response exceeds bounded command intake");
                }
                if let Some((_, schema)) = state.inputs.get(request_id) {
                    let Some(response) = schema.response(resolution) else {
                        return refused(
                            "ACP input response requires original primitive field types and offered enum values",
                        );
                    };
                    if self
                        .commands
                        .try_send(Command::InputAnswer {
                            id: request_id.clone(),
                            response,
                        })
                        .is_err()
                    {
                        return refused("ACP input answer intake closed or full");
                    }
                    return uncertain(
                        "ACP input responder delivery has no consumption acknowledgement; never resend",
                    );
                }
                let Some(option) = resolution.get("optionId").and_then(Value::as_str) else {
                    return refused("permission resolution requires optionId");
                };
                let Some((_, options)) = state.permissions.get(request_id) else {
                    return refused("no original ACP responder remains");
                };
                if !options.iter().any(|id| id == option) {
                    return refused("optionId was not offered by this request");
                }
                if self
                    .commands
                    .try_send(Command::Answer {
                        id: request_id.clone(),
                        option: option.into(),
                    })
                    .is_err()
                {
                    return refused("ACP answer intake closed or full");
                }
                uncertain(
                    "ACP responder delivery has no provider-consumption acknowledgement; never resend",
                )
            }
            CanonicalAction::Reconfigure { revision, target } => {
                if state.turn.is_some() || state.configuring || *revision <= state.revision {
                    return refused(
                        "ACP configuration requires an idle session and newer revision",
                    );
                }
                if matches!(
                    self.shared.provider,
                    "grok" | "copilot" | "deepSeek" | "openCode" | "muse"
                ) && target.model.is_none()
                {
                    return refused("provider requires a model when changing effort");
                }
                let native = native_target(self.shared.provider, &state.config, target);
                if config_writes(self.shared.provider, &state.config, &native).is_err() {
                    return refused(
                        "ACP configuration must use advertised model/effort values and supported options",
                    );
                }
                if self
                    .commands
                    .try_send(Command::Configure {
                        revision: *revision,
                        target: target.clone(),
                    })
                    .is_err()
                {
                    return refused("ACP configuration intake closed or full");
                }
                state.configuring = true;
                uncertain("configuration queued; activation requires original provider response")
            }
            _ => refused("action not supported by ACP adapter"),
        }
    }
    fn cancel(&mut self, turn_id: Uuid) -> CancelOutcome {
        let state = self.shared.state.lock().unwrap();
        if state.turn.as_ref().is_none_or(|t| t.id != turn_id) {
            return CancelOutcome::NotRunning;
        }
        if self.commands.try_send(Command::Cancel(turn_id)).is_err() {
            return CancelOutcome::Failed {
                detail: "ACP cancel intake closed or full".into(),
            };
        }
        CancelOutcome::Unknown {
            detail:
                "ACP cancel is a notification; wait for the original prompt's cancelled response"
                    .into(),
        }
    }
    fn terminate(&mut self) -> Termination {
        self.shared.stopping.store(true, Ordering::Release);
        self.commands.close();
        let _ = self.shared.stop.try_send(());
        if self.shared.ended.load(Ordering::Acquire) {
            Termination::Confirmed
        } else {
            Termination::Unconfirmed {
                detail: "ACP cancellation/teardown requested; child exit not yet observed".into(),
            }
        }
    }
    fn alive(&self) -> bool {
        self.shared.live.load(Ordering::Acquire)
            && !self.shared.stopping.load(Ordering::Acquire)
            && !self.shared.overflow.load(Ordering::Acquire)
    }
    fn offline_matrix(&self) -> OfflineMatrix {
        OfflineMatrix {
            native_ops: vec![
                "ACP-native tools under provider defaults; grant mapping unqualified".into(),
            ],
            revocation: Enforcement::Unavailable,
            callback_deadline: DeadlineBound::Unmeasured,
            can_pause_intake: false,
            cancellation: CancellationLimit::ProviderOnly,
        }
    }
}
impl Drop for AcpHandle {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

// The watchdog follows the runtime PID, never a daemon or app PID. The main
// shell execs the provider, so the child's wait handle remains its real owner.
#[cfg(unix)]
const GUARDIAN: &str = r#"
runtime=$1
shift
provider=$$
(
  exec </dev/null
  trap '' TERM
  while kill -0 "$runtime" 2>/dev/null && kill -0 "$provider" 2>/dev/null; do
    sleep 1
  done
  kill -KILL -- "-$provider" 2>/dev/null || true
) &
exec "$@"
"#;

const MAX_LINE_BYTES: usize = 1024 * 1024;
async fn bounded_line<R: futures::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    use futures::AsyncBufReadExt;
    let mut line = Vec::new();
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "partial ACP record",
            ));
        }
        let newline = chunk.iter().position(|b| *b == b'\n');
        let count = newline.map_or(chunk.len(), |n| n + 1);
        if line.len() + count > MAX_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACP record exceeds bounded intake",
            ));
        }
        line.extend_from_slice(&chunk[..count]);
        reader.consume_unpin(count);
        if newline.is_some() {
            line.pop();
            return String::from_utf8(line).map(Some).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid ACP UTF-8")
            });
        }
    }
}

#[cfg(unix)]
fn normalize_signals() -> std::io::Result<()> {
    // SAFETY: the initialized sigset is confined to this worker; only SIGCHLD
    // is unblocked so async_process can observe and reap its owned child.
    unsafe {
        let mut signals = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        if libc::sigemptyset(signals.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut signals = signals.assume_init();
        if libc::sigaddset(&mut signals, libc::SIGCHLD) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let code = libc::pthread_sigmask(libc::SIG_UNBLOCK, &signals, std::ptr::null_mut());
        if code != 0 {
            return Err(std::io::Error::from_raw_os_error(code));
        }
    }
    Ok(())
}

struct GroupGuard(Option<u32>);
impl Drop for GroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: spawn_process created a new process group whose leader is
        // this owned child's PID. No controller or unrelated PID is used.
        if let Some(pid) = self.0.take() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

async fn run_owned(
    binary: PathBuf,
    launch: Launch,
    requested: RequestedConfig,
    commands: smol::channel::Receiver<Command>,
    stop: smol::channel::Receiver<()>,
    shared: Arc<Shared>,
    ready: SyncSender<()>,
) -> agent_client_protocol::Result<()> {
    use futures::{AsyncReadExt, AsyncWriteExt};
    #[cfg(unix)]
    normalize_signals().map_err(agent_client_protocol::Error::into_internal_error)?;
    let mut provider_args = Vec::new();
    // A runtime adapter must never lend inherited employee/controller tokens
    // or the old daemon address to a newly admitted provider session. Only
    // the launch-provisioned ingress pairs may re-enter after the scrub.
    for name in std::env::vars_os().map(|(name, _)| name) {
        if let Some(name) = name
            .to_str()
            .filter(|name| name.starts_with("GODDARD_") || name.starts_with("WAKU_"))
        {
            provider_args.extend(["-u".to_owned(), name.to_owned()]);
        }
    }
    provider_args.extend(["-C".into(), launch.cwd.to_string_lossy().into_owned()]);
    // env(1) takes options first, then name=value assignments, then the
    // utility — assignments belong between `-C` and the provider binary.
    if let Some(agent) = &launch.agent {
        for (name, value) in agent_ingress_env(agent, std::env::var_os("PATH").as_deref()) {
            provider_args.push(format!(
                "{}={}",
                name.to_string_lossy(),
                value.to_string_lossy()
            ));
        }
    }
    if shared.provider == "grok" {
        provider_args.push("GROK_OAUTH2_REFERRER=waku".into());
    }
    if let Some(bridge) = &shared.bridge {
        provider_args.extend([
            bridge.executable.to_string_lossy().into_owned(),
            "--provider-bridge".into(),
            shared.provider.into(),
        ]);
        if bridge.mcp.is_some() {
            provider_args.push("--mcp-stdin".into());
        }
        if let Some(choices) = &bridge.subagents {
            provider_args.extend(["--subagents".into(), choices.clone()]);
        }
    }
    provider_args.push(binary.to_string_lossy().into_owned());
    match shared.provider {
        "claude" | "amp" | "pi" | "ohMyPi" | "copilot" | "deepSeek" | "openCode" | "muse" => {
            let Some(bridge) = &shared.bridge else {
                return Err(config_error("missing Go provider bridge"));
            };
            provider_args.extend([
                bridge.mode.clone(),
                requested.model.clone().unwrap_or_default(),
                requested.effort.clone().unwrap_or_default(),
            ]);
            if let Some(preset) = &bridge.preset {
                provider_args.extend(["--agent-preset".into(), preset.clone()]);
            }
            if let Some(tier) = requested.options.get("contextTier").and_then(Value::as_str) {
                provider_args.extend(["--context-tier".into(), tier.into()]);
            }
            if let Some(id) = &bridge.resume {
                provider_args.push(id.clone());
            }
            if let Some(path) = &bridge.resume_detail {
                provider_args.push(path.clone());
            }
            if bridge.fast {
                provider_args.push("--fast".into());
            }
        }
        "droid" => provider_args.extend(["exec".into(), "--output-format".into(), "acp".into()]),
        "grok" => {
            provider_args.push("agent".into());
            if let Some(effort) = requested.effort.as_ref().filter(|e| !e.is_empty()) {
                provider_args.extend(["--reasoning-effort".into(), effort.clone()]);
            }
            provider_args.push("stdio".into());
        }
        _ => provider_args.push("acp".into()),
    }
    #[cfg(unix)]
    let config = AcpAgentConfig::new("/bin/sh").args(
        [
            "-c".into(),
            GUARDIAN.into(),
            format!("goddard-runtime-{}", shared.provider),
            std::process::id().to_string(),
            "/usr/bin/env".into(),
        ]
        .into_iter()
        .chain(provider_args),
    );
    #[cfg(not(unix))]
    let config = AcpAgentConfig::new("/usr/bin/env").args(provider_args);
    let agent = AcpAgent::new(config);
    let (mut stdin, stdout, mut stderr, mut child) = agent.spawn_process()?;
    let pid = child.id();
    shared.owned_pid.store(pid, Ordering::Release);
    let mut cleanup = GroupGuard(Some(pid));
    // Keep MCP secrets off argv and out of the provider environment.
    // The pinned bridge consumes this bounded frame before the ACP handshake.
    if let Some(data) = shared
        .bridge
        .as_ref()
        .and_then(|bridge| bridge.mcp.as_ref())
    {
        let send = async {
            stdin.write_all(&(data.len() as u32).to_be_bytes()).await?;
            stdin.write_all(data).await?;
            stdin.flush().await
        };
        send.await
            .map_err(agent_client_protocol::Error::into_internal_error)?;
    }
    let outgoing = futures::sink::unfold(stdin, |mut stdin, line: String| async move {
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok::<_, std::io::Error>(stdin)
    });
    let incoming = futures::stream::try_unfold(
        futures::io::BufReader::new(stdout),
        |mut reader| async move {
            bounded_line(&mut reader)
                .await
                .map(|line| line.map(|line| (line, reader)))
        },
    );
    let stderr_task = smol::spawn(async move {
        // Drain without retaining private diagnostics or unbounded lines.
        let mut buffer = [0_u8; 8192];
        while stderr.read(&mut buffer).await.is_ok_and(|n| n != 0) {}
    });
    let result = smol::future::race(
        connection(
            agent_client_protocol::Lines::new(Box::pin(outgoing), Box::pin(incoming)),
            launch.cwd,
            requested,
            commands,
            shared.clone(),
            ready,
        ),
        smol::future::race(
            async {
                let _ = stop.recv().await;
                Ok(())
            },
            async {
                let _ = child.status().await;
                Ok(())
            },
        ),
    )
    .await;
    // All exits, including request-handler errors, pass through this owner.
    // No automatic respawn or replay follows a broken connection.
    #[cfg(unix)]
    // SAFETY: this is the process group created for the owned child above.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    cleanup.0 = None; // group kill was attempted while the child was still owned
    let ended = smol::future::race(async { child.status().await.is_ok() }, async {
        smol::Timer::after(Duration::from_secs(2)).await;
        false
    })
    .await;
    shared.ended.store(ended, Ordering::Release);
    drop(stderr_task);
    result
}

enum InputFormat {
    Form(Value),
    Cursor(Vec<Value>),
    Muse(Vec<Value>),
    Grok(Vec<Value>),
}

impl InputFormat {
    fn cancel(&self) -> Value {
        match self {
            Self::Grok(_) => serde_json::json!({"outcome":"cancelled"}),
            Self::Cursor(_) => serde_json::json!({"answers":{}}),
            Self::Muse(_) => serde_json::json!({"action":"cancel"}),
            Self::Form(_) => serde_json::json!({"action":"cancel"}),
        }
    }

    fn response(&self, value: &Value) -> Option<Value> {
        match self {
            Self::Form(schema) => valid_input_response(schema, value).then(|| value.clone()),
            Self::Grok(questions) => {
                if value == &serde_json::json!({"action":"cancel"}) {
                    return Some(self.cancel());
                }
                if value.get("outcome")?.as_str()? != "accepted" {
                    return None;
                }
                let answers = value.get("answers")?.as_object()?;
                if !answers.iter().all(|(text, answer)| {
                    questions
                        .iter()
                        .any(|q| q.get("question").and_then(Value::as_str) == Some(text))
                        && answer
                            .as_array()
                            .is_some_and(|a| a.iter().all(Value::is_string))
                }) {
                    return None;
                }
                if let Some(annotations) = value.get("annotations") {
                    for (text, a) in annotations.as_object()? {
                        if !answers.contains_key(text)
                            || !a.as_object()?.iter().all(|(key, v)| {
                                matches!(key.as_str(), "preview" | "notes") && v.is_string()
                            })
                        {
                            return None;
                        }
                    }
                }
                let mut response = serde_json::json!({"outcome":"accepted","answers":answers});
                if let Some(annotations) = value.get("annotations") {
                    response["annotations"] = annotations.clone();
                }
                Some(response)
            }
            Self::Muse(_) if value.get("action").and_then(Value::as_str) == Some("clarify") => {
                let text = value.get("content")?.as_str()?;
                Some(
                    serde_json::json!({"clarification":text.chars().take(500).collect::<String>()}),
                )
            }
            Self::Muse(questions) | Self::Cursor(questions) => {
                if value == &serde_json::json!({"action":"cancel"}) {
                    return Some(self.cancel());
                }
                let answers = value.get("answers")?.as_object()?;
                for (id, answer) in answers {
                    let q = questions
                        .iter()
                        .find(|q| q.get("id").and_then(Value::as_str) == Some(id.as_str()))?;
                    if q.get("allowMultiple").and_then(Value::as_bool) == Some(true) {
                        if !answer.as_array()?.iter().all(Value::is_string) {
                            return None;
                        }
                    } else if !answer.is_string() {
                        return None;
                    }
                }
                Some(serde_json::json!({"answers":answers}))
            }
        }
    }
}

// Elicitation form responses retain the native wire shape. Validate the
// requested primitive field types rather than accepting unrelated answers.
fn valid_input_response(schema: &Value, response: &Value) -> bool {
    let Some(action) = response.get("action").and_then(Value::as_str) else {
        return false;
    };
    if matches!(action, "cancel" | "decline") {
        return response.get("content").is_none();
    }
    if action != "accept" {
        return false;
    }
    let Some(content) = response.get("content").and_then(Value::as_object) else {
        return false;
    };
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return false;
    };
    if schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|fields| {
            fields
                .iter()
                .any(|f| f.as_str().is_none_or(|name| !content.contains_key(name)))
        })
    {
        return false;
    }
    content.iter().all(|(name, value)| {
        let Some(field) = properties.get(name) else {
            return false;
        };
        let typed = match field.get("type").and_then(Value::as_str) {
            Some("string") => value.is_string(),
            Some("boolean") => value.is_boolean(),
            Some("number") => value.is_number(),
            Some("integer") => value.is_i64() || value.is_u64(),
            _ => false,
        };
        typed
            && field
                .get("enum")
                .and_then(Value::as_array)
                .is_none_or(|values| values.contains(value))
    })
}

fn config_error(detail: &str) -> agent_client_protocol::Error {
    agent_client_protocol::Error::internal_error().data(detail)
}

// Map only exact advertised values. Never guess aliases or use a fallback
// model endpoint, which could turn a rejected write into silent substitution.
fn config_option<'a>(
    provider: &str,
    options: &'a [SessionConfigOption],
    model: bool,
) -> Option<&'a SessionConfigOption> {
    if model && provider == "fx" {
        return options.iter().find(|option| {
            option.category == Some(SessionConfigOptionCategory::Model)
                && option.id.to_string().eq_ignore_ascii_case("model")
        });
    }
    let names: &[&str] = if model {
        &["model", "models"]
    } else if provider == "cursor" {
        &["effort", "reasoning", "thought_level"]
    } else if provider == "kimi" {
        &["thinking"]
    } else if provider == "droid" {
        &["reasoning_effort"]
    } else {
        &["thought_level"]
    };
    let category = if model {
        SessionConfigOptionCategory::Model
    } else {
        SessionConfigOptionCategory::ThoughtLevel
    };
    options
        .iter()
        .find(|o| names.contains(&o.id.to_string().as_str()))
        .or_else(|| {
            options
                .iter()
                .find(|o| o.category.as_ref() == Some(&category) && o.id.to_string() != "provider")
        })
}

fn offers(option: &SessionConfigOption, value: &str) -> bool {
    let SessionConfigKind::Select(select) = &option.kind else {
        return false;
    };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(values) => {
            values.iter().any(|o| o.value.to_string() == value)
        }
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .any(|g| g.options.iter().any(|o| o.value.to_string() == value)),
        _ => false,
    }
}

// Fx scopes its advertised models to the active account. Only switch for
// qualified model IDs missing from the current account's catalog.
fn fx_gateway(options: &[SessionConfigOption], target: &RequestedConfig) -> Option<String> {
    let model = target.model.as_deref()?;
    if !model.contains('/') || config_option("fx", options, true).is_some_and(|o| offers(o, model))
    {
        return None;
    }
    let route = options.iter().find(|o| {
        o.category == Some(SessionConfigOptionCategory::Model)
            && o.id.to_string().eq_ignore_ascii_case("provider")
    })?;
    let SessionConfigKind::Select(select) = &route.kind else {
        return None;
    };
    (select.current_value.to_string() != "gateway" && offers(route, "gateway"))
        .then(|| route.id.to_string())
}

// Antigravity advertises either a model plus a separate effort selector
// or one ID containing both values. Use only an advertised representation.
fn native_target(
    provider: &str,
    options: &[SessionConfigOption],
    target: &RequestedConfig,
) -> RequestedConfig {
    let mut native = target.clone();
    if provider == "antigravity"
        && let Some(model) = target.model.as_deref()
        && let Some(option) = config_option(provider, options, true)
        && !offers(option, model)
    {
        let packed = format!("{model}-{}", target.effort.as_deref().unwrap_or("medium"));
        if offers(option, &packed) {
            native.model = Some(packed);
            native.effort = None;
        } else if let Some((base, level)) = model.rsplit_once('-')
            && matches!(level, "low" | "medium" | "high")
            && offers(option, base)
        {
            native.model = Some(base.into());
            native.effort.get_or_insert_with(|| level.into());
        }
    }
    native
}

fn valid_provider_options(provider: &str, target: &RequestedConfig) -> bool {
    if target.options.is_null() {
        return true;
    }
    provider == "copilot"
        && target.model.is_some()
        && target.options.as_object().is_some_and(|o| {
            o.len() == 1
                && matches!(
                    o.get("contextTier").and_then(Value::as_str),
                    Some("default" | "long_context")
                )
        })
}

fn config_writes(
    provider: &str,
    options: &[SessionConfigOption],
    target: &RequestedConfig,
) -> Result<Vec<(String, String)>, &'static str> {
    if target.provider.as_deref().is_some_and(|p| p != provider)
        || !valid_provider_options(provider, target)
    {
        return Err("unsupported ACP configuration");
    }
    if matches!(
        provider,
        "grok" | "copilot" | "deepSeek" | "openCode" | "muse"
    ) {
        if target.model.as_deref().is_some_and(|m| m.trim().is_empty())
            || target
                .effort
                .as_deref()
                .is_some_and(|e| e.trim().is_empty())
        {
            return Err("empty provider model or effort");
        }
        return Ok(Vec::new());
    }
    if provider == "fx"
        && let Some(route) = fx_gateway(options, target)
    {
        return Ok(vec![(route, "gateway".into())]);
    }
    let mut writes = Vec::new();
    for (model, value) in [(true, &target.model), (false, &target.effort)] {
        let Some(value) = value else { continue };
        // These native setters take IDs directly. The bridge publishes
        // the new selection only after the corresponding CLI reply.
        if (provider == "claude" && model) || matches!(provider, "pi" | "ohMyPi") {
            if value.trim().is_empty() {
                return Err("missing native selection");
            }
            let active = config_option(provider, options, model).is_some_and(|o| {
                matches!(&o.kind, SessionConfigKind::Select(s) if s.current_value.to_string()==*value)
            });
            if !active {
                let id = if model { "model" } else { "thought_level" };
                writes.push((id.into(), value.clone()));
            }
            continue;
        }
        let option =
            config_option(provider, options, model).ok_or("configuration option not advertised")?;
        let SessionConfigKind::Select(select) = &option.kind else {
            return Err("configuration is not a select");
        };
        if !offers(option, value) {
            return Err("configuration value not advertised");
        }
        if select.current_value.to_string() != *value {
            writes.push((option.id.to_string(), value.clone()));
        }
    }
    Ok(writes)
}

async fn write_config(
    connection: &ConnectionTo<Agent>,
    session: &agent_client_protocol::schema::v1::SessionId,
    id: String,
    value: &str,
) -> agent_client_protocol::Result<Vec<SessionConfigOption>> {
    let response = smol::future::race(
        connection
            .send_request(SetSessionConfigOptionRequest::new(
                session.clone(),
                id,
                value,
            ))
            .block_task(),
        async {
            smol::Timer::after(Duration::from_secs(10)).await;
            Err(config_error("ACP configuration response deadline"))
        },
    )
    .await?;
    Ok(response.config_options)
}

async fn configure(
    provider: &str,
    connection: &ConnectionTo<Agent>,
    session: &agent_client_protocol::schema::v1::SessionId,
    mut options: Vec<SessionConfigOption>,
    target: &RequestedConfig,
) -> agent_client_protocol::Result<Vec<SessionConfigOption>> {
    let target = &native_target(provider, &options, target);
    config_writes(provider, &options, target).map_err(config_error)?;
    if matches!(
        provider,
        "grok" | "copilot" | "deepSeek" | "openCode" | "muse"
    ) {
        if let Some(model) = target.model.as_deref() {
            let mut params = serde_json::json!({"sessionId":session,"modelId":model});
            if let Some(effort) = target.effort.as_deref() {
                params["_meta"] = serde_json::json!({"reasoningEffort":effort});
            }
            if let Some(tier) = target.options.get("contextTier") {
                params["_meta"]["contextTier"] = tier.clone();
            }
            let request = UntypedMessage::new("session/set_model", params)?;
            let reply = smol::future::race(connection.send_request(request).block_task(), async {
                smol::Timer::after(Duration::from_secs(if provider == "copilot" {
                    30
                } else {
                    10
                }))
                .await;
                Err(config_error("provider model response deadline"))
            })
            .await?;
            // A successful legacy setter can return an empty object. Reject
            // explicit contradictions even when JSON-RPC reports success.
            let effort = reply
                .get("reasoningEffort")
                .or_else(|| reply.pointer("/_meta/reasoningEffort"));
            if !reply.is_object()
                || reply.get("modelId").is_some_and(|v| v != model)
                || reply.get("success") == Some(&Value::Bool(false))
                || reply.get("error").is_some_and(|e| !e.is_null())
                || target
                    .effort
                    .as_deref()
                    .is_some_and(|level| effort.is_some_and(|v| v != level))
            {
                return Err(config_error(
                    "provider did not acknowledge the requested model",
                ));
            }
        }
        return Ok(options);
    }
    if provider == "fx"
        && let Some(route) = fx_gateway(&options, target)
    {
        options = write_config(connection, session, route.clone(), "gateway").await?;
        let confirmed = options.iter().any(|option| {
            option.id.to_string() == route
                && matches!(&option.kind, SessionConfigKind::Select(select)
                    if select.current_value.to_string() == "gateway")
        });
        if !confirmed {
            return Err(config_error("Fx gateway selection was not confirmed"));
        }
        config_writes(provider, &options, target).map_err(config_error)?;
    }
    // Model writes may replace the effort catalog. Revalidate against every
    // returned catalog and verify actual current values before publishing.
    for model in [true, false] {
        let value = if model { &target.model } else { &target.effort };
        let Some(value) = value else { continue };
        let partial = RequestedConfig {
            model: model.then(|| value.clone()),
            effort: (!model).then(|| value.clone()),
            ..Default::default()
        };
        for (id, value) in config_writes(provider, &options, &partial).map_err(config_error)? {
            options = write_config(connection, session, id, &value).await?;
        }
    }
    if !config_writes(provider, &options, target)
        .map_err(config_error)?
        .is_empty()
    {
        return Err(config_error("ACP did not activate requested configuration"));
    }
    Ok(options)
}

fn initial_config(
    provider: &str,
    requested: &RequestedConfig,
    native_session: &str,
    options: &[agent_client_protocol::schema::v1::SessionConfigOption],
    owned_pid: u32,
) -> RequestedConfig {
    use agent_client_protocol::schema::v1::{SessionConfigKind, SessionConfigOptionCategory};
    let current = |category: SessionConfigOptionCategory, names: &[&str]| {
        options
            .iter()
            .find(|option| {
                names
                    .iter()
                    .any(|name| option.id.to_string().eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                options.iter().find(|option| {
                    option.category.as_ref() == Some(&category)
                        && option.id.to_string() != "provider"
                })
            })
            .and_then(|option| match &option.kind {
                SessionConfigKind::Select(select) => Some(select.current_value.to_string()),
                _ => None,
            })
    };
    let mut effective = RequestedConfig {
        provider: Some(provider.into()),
        model: current(SessionConfigOptionCategory::Model, &["model", "models"]),
        effort: current(
            SessionConfigOptionCategory::ThoughtLevel,
            if provider == "cursor" {
                &["effort", "reasoning", "thought_level"]
            } else if provider == "kimi" {
                &["thinking"]
            } else if provider == "droid" {
                &["reasoning_effort"]
            } else {
                &["thought_level"]
            },
        ),
        options: serde_json::json!({"nativeSessionId": native_session, "ownedPid": owned_pid}),
    };
    if matches!(
        provider,
        "grok" | "copilot" | "deepSeek" | "openCode" | "muse"
    ) && requested.model.is_some()
    {
        effective.model = requested.model.clone();
        effective.effort = requested.effort.clone();
        if let Some(tier) = requested.options.get("contextTier") {
            effective.options["contextTier"] = tier.clone();
        }
    }
    if provider == "antigravity"
        && let Some(base) = requested.model.as_deref()
        && let Some(native) = effective.model.as_deref()
        && native != base
        && let Some(level) = native
            .strip_prefix(base)
            .and_then(|suffix| suffix.strip_prefix('-'))
        && matches!(level, "low" | "medium" | "high")
    {
        effective.effort = Some(level.into());
        effective.model = Some(base.into());
    }
    effective
}

// A failed restore must never fork the task onto an empty session.
async fn establish_session(
    connection: &ConnectionTo<Agent>,
    cwd: PathBuf,
    existing: Option<&str>,
    can_resume: bool,
    can_load: bool,
    servers: &[McpServer],
) -> agent_client_protocol::Result<NewSessionResponse> {
    let Some(id) = existing else {
        return connection
            .send_request(NewSessionRequest::new(cwd).mcp_servers(servers.to_vec()))
            .block_task()
            .await;
    };
    if can_resume {
        match connection
            .send_request(
                ResumeSessionRequest::new(id.to_owned(), cwd.clone()).mcp_servers(servers.to_vec()),
            )
            .block_task()
            .await
        {
            Ok(session) => {
                return Ok(NewSessionResponse::new(id.to_owned())
                    .modes(session.modes)
                    .config_options(session.config_options));
            }
            Err(error) if !can_load => return Err(error),
            Err(_) => {}
        }
    }
    if !can_load {
        return Err(config_error(
            "ACP provider cannot restore the saved session",
        ));
    }
    // Some agents briefly retain the session lock after a host exits.
    let mut retries = 6;
    loop {
        match connection
            .send_request(
                LoadSessionRequest::new(id.to_owned(), cwd.clone()).mcp_servers(servers.to_vec()),
            )
            .block_task()
            .await
        {
            Ok(session) => {
                return Ok(NewSessionResponse::new(id.to_owned())
                    .modes(session.modes)
                    .config_options(session.config_options));
            }
            Err(error) => {
                let retryable =
                    error
                        .data
                        .as_ref()
                        .and_then(Value::as_object)
                        .is_some_and(|data| {
                            data.iter().any(|(key, value)| {
                                key.rsplit('/').next() == Some("retryable")
                                    && value.as_bool() == Some(true)
                            })
                        });
                if !retryable || retries == 0 {
                    return Err(error);
                }
                retries -= 1;
                smol::Timer::after(Duration::from_millis(400)).await;
            }
        }
    }
}

async fn connection(
    agent: impl ConnectTo<Client>,
    cwd: PathBuf,
    requested: RequestedConfig,
    commands: smol::channel::Receiver<Command>,
    shared: Arc<Shared>,
    ready: SyncSender<()>,
) -> agent_client_protocol::Result<()> {
    Client.builder().name(format!("goddard-stable-{}", shared.provider))
        .on_receive_notification({
            let shared = shared.clone();
            async move |update: SessionNotification, _connection| {
                let mut state = shared.state.lock().unwrap();
                if state.native_session.as_deref() != Some(update.session_id.to_string().as_str()) { return Ok(()); }
                let delta = serde_json::to_value(&update.update)?;
                if let Some(expected) = shared.access_mode.as_deref()
                    && delta.get("sessionUpdate").and_then(Value::as_str) == Some("current_mode_update")
                {
                    if !delta.get("currentModeId").and_then(Value::as_str).is_some_and(|actual| actual.eq_ignore_ascii_case(expected)) {
                        shared.live.store(false, Ordering::Release);
                        shared.commands.close();
                        shared.emit(ProviderEvent::ProviderFailed { detail: "ACP access mode changed outside the session".into() });
                        let _ = shared.stop.try_send(());
                    }
                    return Ok(());
                }
                if let Some(turn) = state.turn.as_mut() {
                    let kind = delta.get("sessionUpdate").and_then(Value::as_str);
                    if shared.provider == "fx" && !turn.produced_content && kind == Some("agent_message_chunk")
                        && delta.pointer("/content/text").and_then(Value::as_str)
                            .is_some_and(|text| text.starts_with("[context] ") || text.starts_with("skill discovery warning: ")) {
                        return Ok(());
                    }
                    if matches!(kind, Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan")) {
                        turn.produced_content = true;
                    }
                }
                // Configuration/title updates are not proof that a prompt ran.
                if matches!(delta.get("sessionUpdate").and_then(Value::as_str), Some("user_message_chunk" | "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan")) {
                    shared.started(&mut state);
                }
                if let Some(turn) = &state.turn { shared.emit(ProviderEvent::TurnDelta { turn_id: turn.id, delta }); }
                Ok(())
            }
        }, agent_client_protocol::on_receive_notification!())
        .on_receive_request({
            let shared = shared.clone();
            async move |request: RequestPermissionRequest, responder: Responder<RequestPermissionResponse>, _connection| {
                let mut state = shared.state.lock().unwrap();
                if state.native_session.as_deref() != Some(request.session_id.to_string().as_str()) || state.turn.is_none() || shared.stopping.load(Ordering::Acquire) {
                    return responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
                }
                shared.started(&mut state);
                if state.permissions.len() + state.inputs.len() >= 64 {
                    responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled))?;
                    shared.emit(ProviderEvent::ProviderFailed { detail: "ACP pending permission capacity exhausted; interrupting transport".into() });
                    shared.commands.close();
                    let _ = shared.stop.try_send(());
                    return Ok(());
                }
                let id = responder.id().to_string();
                let options = request.options.iter().map(|o| o.option_id.to_string()).collect();
                let subject = serde_json::to_value(&request)?;
                state.permissions.insert(id.clone(), (responder, options));
                shared.emit(ProviderEvent::RequestOpened { request_id: id, class: RequestClass::Approval, subject, deadline_ms: None });
                Ok(())
            }
        }, agent_client_protocol::on_receive_request!())
        .on_receive_request({
            let shared = shared.clone();
            async move |request: UntypedMessage, responder: Responder<Value>, _connection| {
                let mut params = request.params();
                if shared.provider=="grok" && matches!(params.get("method").and_then(Value::as_str),Some("_x.ai/ask_user_question"|"x.ai/ask_user_question")) {
                    params=params.get("params").unwrap_or(params);
                }
                let (format,subject) = match request.method() {
                    "_x.ai/ask_user_question" | "x.ai/ask_user_question" if shared.provider=="grok" => {
                        let questions=params.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();
                        if !questions.iter().any(|q|q.get("question").and_then(Value::as_str).is_some_and(|p|!p.trim().is_empty())) {
                            responder.respond(serde_json::json!({"outcome":"cancelled"}))?;
                            return Ok(Handled::Yes);
                        }
                        let subject=serde_json::json!({"grokQuestions":questions});
                        (InputFormat::Grok(questions),subject)
                    }
                    method if (method=="cursor/ask_question" && shared.provider=="cursor")
                        || (method=="goddard/ask_question" && matches!(shared.provider,"claude"|"copilot"|"deepSeek"|"openCode"|"muse")) => {
                        let questions=params.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();
                        if !questions.iter().any(|q|q.get("prompt").and_then(Value::as_str).is_some_and(|p|!p.trim().is_empty())) {
                            responder.respond(serde_json::json!({"answers":{}}))?;
                            return Ok(Handled::Yes);
                        }
                        let subject=serde_json::json!({"cursorQuestions":questions});
                        let format=if shared.provider=="muse" {InputFormat::Muse(questions)} else {InputFormat::Cursor(questions)};
                        (format,subject)
                    }
                    "elicitation/create" => {
                        let schema=params.get("requestedSchema");
                        if schema.is_none_or(|s| s.get("type").and_then(Value::as_str) != Some("object"))
                            || params.get("mode").is_some_and(|m| m != "form") {
                            responder.respond(serde_json::json!({"action":"cancel"}))?;
                            return Ok(Handled::Yes);
                        }
                        (InputFormat::Form(schema.unwrap().clone()),params.clone())
                    }
                    _=>return Ok(Handled::No { message: (request, responder), retry: false }),
                };
                let mut state=shared.state.lock().unwrap();
                if state.turn.is_none() || shared.stopping.load(Ordering::Acquire)
                    || params.get("sessionId").is_some_and(|id| id.as_str() != state.native_session.as_deref())
                    || state.permissions.len() + state.inputs.len() >= 64 {
                    responder.respond(format.cancel())?;
                    return Ok(Handled::Yes);
                }
                shared.started(&mut state);
                let id = responder.id().to_string();
                state.inputs.insert(id.clone(), (responder, format));
                shared.emit(ProviderEvent::RequestOpened { request_id: id, class: RequestClass::Input, subject, deadline_ms: None });
                Ok(Handled::Yes)
            }
        }, agent_client_protocol::on_receive_request!())
        .on_receive_notification({
            let shared = shared.clone();
            async move |notice: UntypedMessage, _connection| {
                if shared.provider=="grok" {
                    shared.grok_notice(notice.method(),notice.params());
                }
                if shared.provider == "devin" && notice.method().trim_start_matches('_') == "cognition.ai/agent_stopped" {
                    let cause = notice.params().get("cause").and_then(Value::as_str);
                    let state = shared.state.lock().unwrap();
                    if cause.is_some_and(|c| c != "complete" && !state.turn.as_ref().is_some_and(|t|
                        (c == "cancelled" && (t.cancel_requested || t.steered)) || (c == "interrupted_by_new_prompt" && t.steered))) {
                        shared.emit(ProviderEvent::ProviderFailed { detail: "ACP reported an external stop; turn outcome uncertain".into() });
                        shared.commands.close();
                        let _ = shared.stop.try_send(());
                    }
                }
                Ok(())
            }
        }, agent_client_protocol::on_receive_notification!())
        .connect_with(agent, async move |connection: ConnectionTo<Agent>| {
            let mut capabilities=ClientCapabilities::new().terminal(false);
            if shared.provider=="cursor" {
                let mut meta=serde_json::Map::new();
                meta.insert("parameterizedModelPicker".into(),Value::Bool(true));
                capabilities=capabilities.meta(meta);
            }
            let initialized = connection.send_request(InitializeRequest::new(ProtocolVersion::V1).client_capabilities(capabilities).client_info(Implementation::new("goddard-runtime", env!("CARGO_PKG_VERSION")))).block_task().await?;
            let caps = initialized.agent_capabilities;
            let bridge_steer = caps.meta.as_ref().and_then(|m| m.get("goddardUserSteer")).and_then(Value::as_bool)==Some(true);
            let http_mcp = caps.mcp_capabilities.http;
            let servers:Vec<_>=shared.mcp_servers.iter().filter(|server|http_mcp || !matches!(server,McpServer::Http(_))).cloned().collect();
            let session = establish_session(&connection, cwd, shared.resume_session.as_deref(), caps.session_capabilities.resume.is_some(), caps.load_session, &servers).await?;
            if shared.provider=="cursor" && let Some(modes)=session.modes.as_ref()
                && modes.current_mode_id.to_string().eq_ignore_ascii_case("plan")
                && let Some(mode)=modes.available_modes.iter().find(|m| matches!(m.id.to_string().to_ascii_lowercase().as_str(),"agent"|"default"))
            {
                connection.send_request(SetSessionModeRequest::new(session.session_id.clone(),mode.id.clone())).block_task().await?;
            }
            if shared.provider == "antigravity" {
                let desired = shared.access_mode.clone().ok_or_else(|| config_error("missing Antigravity access mode"))?;
                connection.send_request(SetSessionModeRequest::new(session.session_id.clone(), desired)).block_task().await?;
            } else if let Some(desired) = shared.access_mode.as_deref() {
                let modes = session.modes.as_ref().ok_or_else(|| config_error("missing ACP access modes"))?;
                let mode = modes.available_modes.iter()
                    .find(|mode| mode.id.to_string().eq_ignore_ascii_case(desired))
                    .ok_or_else(|| config_error("ACP access mode not offered"))?;
                if modes.current_mode_id != mode.id {
                    connection.send_request(SetSessionModeRequest::new(session.session_id.clone(), mode.id.clone())).block_task().await?;
                }
            }
            let config = configure(shared.provider, &connection, &session.session_id, session.config_options.unwrap_or_default(), &requested).await?;
            let mut effective = initial_config(shared.provider, &requested, &session.session_id.to_string(), &config, shared.owned_pid.load(Ordering::Acquire));
            if native_mcp(shared.provider) {
                effective.options["httpMcpSupported"]=Value::Bool(http_mcp);
            }
            let session_id = session.session_id;
            {
                let mut state = shared.state.lock().unwrap();
                state.native_session = Some(session_id.to_string());
                state.config = config;
                shared.live.store(true, Ordering::Release);
                shared.emit(ProviderEvent::SessionLive);
                shared.emit(ProviderEvent::ConfigActivated { revision: 0, boundary: ActivationBoundary::Immediate, effective });
                let _ = ready.try_send(());
            }
            while let Ok(command) = commands.recv().await {
                if shared.stopping.load(Ordering::Acquire) || shared.overflow.load(Ordering::Acquire) { break; }
                match command {
                    Command::Prompt { turn_id, delivery_id, text, steer: Some(steer), .. }
                        if matches!(shared.provider, "claude" | "amp" | "pi" | "ohMyPi" | "deepSeek" | "openCode" | "copilot" | "muse") => {
                        let state = shared.state.lock().unwrap();
                        if !bridge_steer || state.turn.as_ref().is_none_or(|t| t.id != turn_id || t.delivery != delivery_id || t.cancel_requested) {
                            let _ = steer.registered.try_send(false);
                            continue;
                        }
                        // Older bridges must never interpret a steer as a new prompt.
                        let mut meta = serde_json::Map::new();
                        meta.insert("goddardUserSteer".into(), Value::String(text.clone()));
                        let request = PromptRequest::new(session_id.clone(), vec![]).meta(meta);
                        let callback = shared.clone();
                        connection.send_request(request).on_receiving_result(async move |result| {
                            let Some(accepted) = result.ok().and_then(|r| r.meta)
                                .and_then(|m| m.get("goddardSteerAccepted").and_then(Value::as_bool)) else {
                                return Ok(());
                            };
                            let _state = callback.state.lock().unwrap();
                            if accepted && let Some(hidden) = steer.user_hidden {
                                callback.emit(ProviderEvent::UserSteerAccepted { turn_id, delivery_id:steer.delivery, message:text, hidden });
                            }
                            if !callback.overflow.load(Ordering::Acquire) {
                                let _ = steer.registered.try_send(accepted);
                            }
                            Ok(())
                        })?;
                    }
                    Command::Prompt { turn_id, delivery_id, text, compact, steer } => {
                        let kimi_session = (shared.provider == "kimi").then(|| session_id.to_string());
                        let wire = if let Some(native) = kimi_session {
                            Some(smol::unblock(move || {
                                let offset = waku_kimi_wire::wire_offset(&native);
                                (native, offset)
                            }).await)
                        } else { None };
                        // Older bridges reject empty blocks. A missing extension
                        // must never turn compaction into an ordinary prompt.
                        let accepted_text = steer.as_ref().and_then(|s| s.user_hidden).map(|hidden| (text.clone(),hidden));
                        let blocks = if compact { vec![] } else { vec![ContentBlock::Text(TextContent::new(text))] };
                        let mut prompt=PromptRequest::new(session_id.clone(), blocks);
                        if compact {
                            let mut meta=serde_json::Map::new();
                            meta.insert("goddardCompact".into(),Value::Bool(true));
                            prompt=prompt.meta(meta);
                        }
                        let prompt_id = steer.as_ref().map_or(delivery_id, |s| s.delivery);
                        if shared.provider=="grok" {
                            let mut meta=serde_json::Map::new();
                            let id=Value::String(format!("waku-{prompt_id}"));
                            meta.insert("promptId".into(),id.clone());
                            meta.insert("requestId".into(),id);
                            prompt=prompt.meta(meta);
                        }
                        // Registration and acceptance share the response callback's
                        // lease so the original turn cannot finish between them.
                        let mut lease = steer.as_ref().map(|_| shared.state.lock().unwrap());
                        if let (Some(steer), Some(state)) = (&steer, &lease)
                            && state.turn.as_ref().is_none_or(|t| t.id != turn_id || t.delivery != delivery_id || t.cancel_requested || t.pending_prompts.contains(&prompt_id) || t.pending_prompts.len() >= 64)
                        {
                            let _ = steer.registered.try_send(false);
                            continue;
                        }
                        let sent=connection.send_request(prompt);
                        let callback = shared.clone();
                        sent.on_receiving_result(async move |result| {
                            // Kimi sometimes flushes a failed turn after an empty
                            // end_turn response. Never block the SDK or hold the
                            // adapter state lock while waiting for that record.
                            let mut native_failure = None;
                            if let Some((native, offset)) = wire
                                && result.as_ref().is_ok_and(|r| r.stop_reason == StopReason::EndTurn)
                                && callback.state.lock().unwrap().turn.as_ref().is_some_and(|t| t.id == turn_id && !t.produced_content)
                            {
                                native_failure = smol::unblock(move || waku_kimi_wire::turn_failure(&native, offset)).await;
                            }
                            let mut state = callback.state.lock().unwrap();
                            if state.turn.as_ref().is_none_or(|t| t.id != turn_id || t.delivery != delivery_id) { return Ok(()); }
                            if result.is_ok() { callback.started(&mut state); }
                            // Native ACP steers are concurrent prompts in one batch.
                            // A superseded prompt can report cancellation in either order.
                            let turn = state.turn.as_mut().unwrap();
                            // Grok can send both an extension and the typed reply.
                            let Some(index) = turn.pending_prompts.iter().position(|id| *id == prompt_id) else { return Ok(()) };
                            turn.pending_prompts.remove(index);
                            if native_failure.is_some() { turn.wire_failure = native_failure; }
                            if result.as_ref().is_ok_and(|r| matches!(r.stop_reason, StopReason::EndTurn | StopReason::Cancelled)) && !turn.pending_prompts.is_empty() {
                                if let Ok(response) = result && response.stop_reason == StopReason::EndTurn {
                                    turn.clean_reply = Some(serde_json::to_value(response)?);
                                }
                                return Ok(());
                            }
                            let turn = state.turn.take().unwrap();
                            match result {
                                _ if turn.grok_stop.is_some()=>callback.finish_grok(turn, None),
                                Ok(_) if !turn.produced_content && turn.wire_failure.is_some() =>
                                    callback.emit(ProviderEvent::TurnCompleted { turn_id, result: serde_json::json!({"status":"failed","nativeFailure":turn.wire_failure}) }),
                                Ok(response) if response.stop_reason == StopReason::Cancelled && turn.clean_reply.is_some() =>
                                    callback.emit(ProviderEvent::TurnCompleted { turn_id, result: turn.clean_reply.unwrap() }),
                                Ok(response) if response.stop_reason == StopReason::Cancelled && turn.cancel_requested => callback.emit(ProviderEvent::TurnCancelled { turn_id }),
                                Ok(response) if response.stop_reason == StopReason::EndTurn => {
                                    let failure = if matches!(callback.provider, "claude" | "amp" | "pi" | "ohMyPi" | "copilot" | "deepSeek" | "openCode" | "muse") {
                                        response.meta.as_ref().and_then(|meta| meta.get("goddardFailure"))
                                            .and_then(serde_json::Value::as_str).map(str::to_owned)
                                    } else {
                                        None
                                    };
                                    let result = match failure {
                                        Some(detail) => serde_json::json!({"status":"failed","nativeFailure":detail}),
                                        None => serde_json::to_value(response)?,
                                    };
                                    callback.emit(ProviderEvent::TurnCompleted { turn_id, result });
                                }
                                other => {
                                    let detail = match other {
                                        Ok(response) => match response.stop_reason {
                                            StopReason::MaxTokens => "ACP exhausted its context budget",
                                            StopReason::Refusal => "ACP refused the turn",
                                            StopReason::MaxTurnRequests => "ACP exhausted its turn request budget",
                                            StopReason::Cancelled => "ACP cancelled without this runtime requesting cancellation",
                                            _ => "ACP reported an unsupported stop reason",
                                        },
                                        Err(_) => "ACP prompt response failed; delivery/outcome uncertain",
                                    };
                                    callback.emit(ProviderEvent::ProviderFailed { detail: detail.into() });
                                    callback.commands.close();
                                    let _ = callback.stop.try_send(());
                                }
                            }
                            for (_, (responder, format)) in state.inputs.drain() {
                                let _ = responder.respond(format.cancel());
                            }
                            for (_, (responder, _)) in state.permissions.drain() {
                                let _ = responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
                            }
                            Ok(())
                        })?;
                        if let (Some(steer), Some(state)) = (steer, lease.as_mut()) {
                            let turn=state.turn.as_mut().unwrap();
                            turn.pending_prompts.push(prompt_id);
                            turn.steered=true;
                            if let Some((message,hidden)) = accepted_text {
                                shared.emit(ProviderEvent::UserSteerAccepted { turn_id, delivery_id:steer.delivery, message, hidden });
                            }
                            if !shared.overflow.load(Ordering::Acquire) {
                                let _ = steer.registered.try_send(true);
                            }
                        }
                    }
                    Command::Configure { revision, target } => {
                        let options = shared.state.lock().unwrap().config.clone();
                        // A failed/ambiguous multi-write cannot claim the old or new
                        // configuration. End transport rather than silently dispatch.
                        let options = configure(shared.provider, &connection, &session_id, options, &target).await?;
                        let mut state = shared.state.lock().unwrap();
                        let effective = initial_config(shared.provider, &target, &session_id.to_string(), &options, shared.owned_pid.load(Ordering::Acquire));
                        state.config = options;
                        state.revision = revision;
                        state.configuring = false;
                        shared.emit(ProviderEvent::ConfigActivated { revision, boundary: ActivationBoundary::Immediate, effective });
                    }
                    Command::Cancel(turn_id) => {
                        let mut state = shared.state.lock().unwrap();
                        if let Some(turn) = &mut state.turn && turn.id == turn_id {
                            connection.send_notification(CancelNotification::new(session_id.clone()))?;
                            turn.cancel_requested = true;
                            for (_, (responder, format)) in state.inputs.drain() {
                                let _ = responder.respond(format.cancel());
                            }
                            for (_, (responder, _)) in state.permissions.drain() {
                                let _ = responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
                            }
                        }
                    }
                    Command::InputAnswer { id, response } => {
                        if let Some((responder, _)) = shared.state.lock().unwrap().inputs.remove(&id) {
                            responder.respond(response)?;
                        }
                    }
                    Command::Answer { id, option } => {
                        let mut state = shared.state.lock().unwrap();
                        if let Some((responder, _)) = state.permissions.remove(&id) {
                            responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option))))?;
                            // Successful enqueue on SDK transport is not provider
                            // consumption. No fabricated RequestAnswered event.
                        }
                    }
                }
            }
            Ok(())
        }).await
}

#[cfg(all(test, unix))]
mod tests;
