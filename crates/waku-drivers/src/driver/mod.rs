//! Local provider runtime owned by `goddard-daemon`.

mod acp;
mod activity;
mod amp;
mod claude;
mod cloud;
mod codex;
mod computer_use;
mod coordinator_delivery;
pub use coordinator_delivery::deliver_coordinator_package;
mod copilot;
mod deepseek;
mod mcp;
mod muse;
mod opencode;
mod opencode_computer_use;
mod pi;
pub mod session_import;
mod stable_projection;
mod support;
pub use stable_projection::NativeEventProjection;
pub mod timeline;
mod title_refresh;

pub use computer_use::ComputerUseRuntime;
pub use computer_use::cli::Service as ComputerUseService;
#[cfg(any(test, feature = "test-support"))]
pub use computer_use::cli::bind_for_test as bind_computer_use_for_test;
pub use computer_use::cli::for_task as computer_use_service;
pub use computer_use::hint as computer_use_hint;
pub use mcp::McpServerSpec;

pub(crate) use acp::{catalog_agent, discover_devin_models_via_acp};

pub fn set_computer_use_enabled_for_runtimes(enabled: bool) {
    computer_use::set_enabled_for_runtimes(enabled);
}

pub fn revoke_computer_app_grants_for_runtimes() {
    computer_use::revoke_app_grants_for_runtimes();
}

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Receiver, SendError, Sender, unbounded};

use crate::computer_use::ComputerToolRequest;
use crate::model::{
    BackgroundWorkKey, DriverEvent, GoalOperation, MessageAttachment, ProviderKind,
    ProviderResumeCursor, RuntimeMode, UserInputAnswer,
};

/// Provider events remain synchronous to send from reader threads, while the
/// bounded wake channel lets the UI sleep until at least one event is ready.
/// Multiple provider writes coalesce into one wake without ever blocking the
/// provider or dropping the events themselves.
#[derive(Clone)]
pub struct DriverEventSender {
    events: Sender<DriverEvent>,
    wake: smol::channel::Sender<()>,
    process_anchor: Option<Arc<PathBuf>>,
    timeline: Option<timeline::RuntimeTimeline>,
}

impl DriverEventSender {
    pub fn with_timeline(mut self, timeline: timeline::RuntimeTimeline) -> Self {
        self.timeline = Some(timeline);
        self
    }

    pub(crate) fn trace(&self, event: timeline::Event) {
        if let Some(timeline) = &self.timeline {
            timeline.record(event);
        }
    }

    /// The daemon supplies a unique path for this runtime's owned process.
    /// Shared provider services deliberately do not register a task owner.
    pub fn with_process_anchor(mut self, path: PathBuf) -> Self {
        self.process_anchor = Some(Arc::new(path));
        self
    }

    pub fn process_anchor(&self) -> Option<&std::path::Path> {
        self.process_anchor.as_deref().map(PathBuf::as_path)
    }

    pub(crate) fn trace_first_update(&self, replaying: bool) {
        if let Some(timeline) = &self.timeline {
            timeline.first_update(replaying);
        }
    }

    pub fn record_process(&self, pid: u32) -> std::io::Result<()> {
        if let Some(path) = self.process_anchor() {
            let birth = i32::try_from(pid)
                .ok()
                .and_then(waku_base::process_identity::start_time)
                .ok_or_else(|| std::io::Error::other("provider process identity unavailable"))?;
            std::fs::write(path, format!("{pid} {birth}"))?;
        }
        Ok(())
    }

    pub fn send(&self, event: DriverEvent) -> Result<(), SendError<DriverEvent>> {
        let trace = match &event {
            DriverEvent::Connected { .. } => Some(timeline::Event::Connected),
            DriverEvent::TurnStarted => Some(timeline::Event::ProviderStarted),
            DriverEvent::TurnFinished { success, .. } => {
                Some(timeline::Event::TurnFinished { success: *success })
            }
            DriverEvent::ProcessExited | DriverEvent::RuntimeLost => {
                Some(timeline::Event::ConnectionExited)
            }
            DriverEvent::Error(_) | DriverEvent::LocalizedError { .. } => {
                Some(timeline::Event::ProviderError)
            }
            _ => None,
        };
        if let Some(trace) = trace {
            self.trace(trace);
        }
        self.events.send(event)?;
        let _ = self.wake.try_send(());
        Ok(())
    }
}

pub(crate) trait DriverEventSink {
    fn send(&self, event: DriverEvent) -> Result<(), SendError<DriverEvent>>;
}

impl DriverEventSink for DriverEventSender {
    fn send(&self, event: DriverEvent) -> Result<(), SendError<DriverEvent>> {
        DriverEventSender::send(self, event)
    }
}

#[cfg(test)]
impl DriverEventSink for Sender<DriverEvent> {
    fn send(&self, event: DriverEvent) -> Result<(), SendError<DriverEvent>> {
        Sender::send(self, event)
    }
}

pub fn event_channel(
    wake: smol::channel::Sender<()>,
) -> (DriverEventSender, Receiver<DriverEvent>) {
    let (events, receiver) = unbounded();
    (
        DriverEventSender {
            events,
            wake,
            process_anchor: None,
            timeline: None,
        },
        receiver,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_event_channel() -> (DriverEventSender, Receiver<DriverEvent>) {
    let (wake, _wakes) = smol::channel::bounded(1);
    event_channel(wake)
}

#[derive(Clone)]
pub struct DriverHandle {
    inner: Arc<dyn DriverControl>,
    timeline: Option<timeline::RuntimeTimeline>,
    pending_user_cancel: Arc<AtomicBool>,
    applied_options: Arc<parking_lot::Mutex<Option<SessionOptions>>>,
}

impl DriverHandle {
    pub fn from_control(control: Arc<dyn DriverControl>) -> Self {
        Self {
            inner: control,
            timeline: None,
            pending_user_cancel: Arc::new(AtomicBool::new(false)),
            applied_options: Arc::new(parking_lot::Mutex::new(None)),
        }
    }

    /// Record the configuration of a confirmed fresh provider launch.
    pub fn with_initial_options(self, options: SessionOptions) -> Self {
        *self.applied_options.lock() = Some(options);
        self
    }

    /// Keep settings stable until this guard is dropped after prompt delivery.
    /// Cancellation does not acquire this per-runtime configuration guard.
    pub fn prepare_prompt_options(
        &self,
        options: SessionOptions,
    ) -> anyhow::Result<impl Sized + '_> {
        self.prepare_prompt_options_with_cancellation(options, &|| false)
    }

    fn lock_options_until_cancelled(
        &self,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<parking_lot::MutexGuard<'_, Option<SessionOptions>>> {
        // A direct control call can own settings outside the ordered mailbox.
        // Let the mailbox's stopped waiter leave without waiting for that owner.
        while !cancelled() {
            if let Some(guard) = self
                .applied_options
                .try_lock_for(std::time::Duration::from_millis(5))
            {
                return Some(guard);
            }
        }
        None
    }

    pub fn prepare_prompt_options_with_cancellation<'a>(
        &'a self,
        options: SessionOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> anyhow::Result<impl Sized + 'a + use<'a>> {
        if cancelled() {
            return Err(EnqueueStopped.into());
        }
        let mut applied = self
            .lock_options_until_cancelled(cancelled)
            .ok_or(EnqueueStopped)?;
        if cancelled() {
            return Err(EnqueueStopped.into());
        }
        if applied.as_ref() != Some(&options) {
            if !self
                .inner
                .apply_options_with_cancellation(options.clone(), cancelled)
            {
                // A failed update may have partially changed the provider.
                *applied = None;
                if cancelled() {
                    return Err(EnqueueStopped.into());
                }
                return Err(waku_protocol::RpcError::configuration_rejected(
                    "the selected settings could not be applied; restart the task runtime and try again",
                ).into());
            }
            *applied = Some(options);
        }
        if cancelled() {
            return Err(EnqueueStopped.into());
        }
        Ok(applied)
    }

    pub fn with_timeline(mut self, timeline: Option<timeline::RuntimeTimeline>) -> Self {
        self.timeline = timeline;
        self
    }

    pub fn trace_submission(&self, turn_id: uuid::Uuid, message_id: uuid::Uuid) {
        if let Some(timeline) = &self.timeline {
            timeline.submission(turn_id, message_id);
        }
    }

    pub fn trace(&self, event: timeline::Event) {
        if let Some(timeline) = &self.timeline {
            timeline.record(event);
        }
    }

    pub fn coordinator_control(&self) -> &dyn DriverControl {
        self.inner.as_ref()
    }

    pub fn prompt(&self, prompt: String) {
        self.inner.prompt(prompt);
    }

    pub fn prompt_with_attachments(&self, prompt: String, attachments: Vec<MessageAttachment>) {
        self.inner.prompt_with_attachments(prompt, attachments);
    }

    pub fn prompt_with_gate(
        &self,
        prompt: String,
        attachments: Vec<MessageAttachment>,
        gate: &EnqueueGate<'_>,
    ) -> anyhow::Result<()> {
        self.inner.prompt_with_gate(prompt, attachments, gate)
    }

    pub fn steer_with_gate(&self, prompt: String, gate: &EnqueueGate<'_>) -> anyhow::Result<()> {
        self.inner.steer_with_gate(prompt, gate)
    }

    /// Whether this transport can inject a user message into the currently
    /// running turn (steering) instead of starting a new one.
    pub fn supports_steer(&self) -> bool {
        self.inner.supports_steer()
    }

    /// How the launch's scoped `goddard-agent` surface reached this session.
    pub fn agent_surface_delivery(&self) -> AgentSurfaceDelivery {
        self.inner.agent_surface_delivery()
    }

    pub fn steer(&self, prompt: String) {
        self.inner.steer(prompt);
    }

    pub fn cancel(&self) {
        self.trace(timeline::Event::CancellationRequested {
            source: timeline::CancelSource::Controller,
        });
        self.inner.cancel();
    }

    /// Carry the user's intent with this driver owner until its forwarder or
    /// ordered Cancel handler records it. Set it before the provider can settle.
    pub fn cancel_from_user(&self) {
        self.note_user_cancel();
        self.cancel();
    }

    /// Record intent without doing provider I/O at request admission.
    pub fn note_user_cancel(&self) {
        self.pending_user_cancel.store(true, Ordering::Release);
    }

    pub fn take_user_cancel(&self) -> bool {
        self.pending_user_cancel.swap(false, Ordering::AcqRel)
    }

    pub fn clear_user_cancel(&self) {
        self.pending_user_cancel.store(false, Ordering::Release);
    }

    pub fn computer_use_available(&self) -> bool {
        self.inner.computer_use_available()
    }

    pub fn begin_shutdown(&self) {
        self.trace(timeline::Event::ShutdownRequested);
        self.inner.begin_shutdown();
    }

    pub fn cancel_computer_use(&self) {
        self.inner.cancel_computer_use();
    }

    pub fn reload_mcp_servers(&self) {
        self.inner.reload_mcp_servers();
    }

    pub fn refresh_background_work(&self) {
        self.inner.refresh_background_work();
    }

    pub fn stop_background_work(&self, key: BackgroundWorkKey, control_id: String) {
        self.inner.stop_background_work(key, control_id);
    }

    pub fn respond(&self, request_id: String, option_id: String) {
        if !computer_use::respond_approval(&request_id, &option_id) {
            self.inner.respond(request_id, option_id);
        }
    }

    pub fn respond_user_input(&self, request_id: String, answers: Vec<UserInputAnswer>) {
        self.inner.respond_user_input(request_id, answers);
    }

    /// Whether the transport can settle a user-input request without
    /// structured answers — the clarify and dismiss affordances.
    pub fn supports_user_input_actions(&self) -> bool {
        self.inner.supports_user_input_actions()
    }

    pub fn clarify_user_input(&self, request_id: String, content: String) {
        self.inner.clarify_user_input(request_id, content);
    }

    pub fn cancel_user_input(&self, request_id: String) {
        self.inner.cancel_user_input(request_id);
    }

    /// Read or mutate the provider-persisted thread goal. Outcomes arrive
    /// asynchronously as `DriverEvent::GoalUpdated` or `DriverEvent::Error`.
    pub fn goal(&self, operation: GoalOperation) {
        self.inner.goal(operation);
    }

    /// Ask the provider to compact the session's context. Admission,
    /// progress, and the outcome arrive asynchronously through driver
    /// events — a compaction activity card, a turn settle, or
    /// `DriverEvent::Error`.
    pub fn compact(&self) {
        self.inner.compact();
    }

    /// Remove the provider-side record of this session — the transcript
    /// file, server session, or thread nothing will ever resume. Headless
    /// callers (memory distillation) are the only askers; blocking briefly
    /// to confirm the provider accepted the delete is fine since they run on
    /// dedicated threads.
    pub fn delete_provider_session(&self) {
        self.inner.delete_provider_session();
    }

    pub fn run_computer_tool(&self, request: ComputerToolRequest) {
        self.inner.run_computer_tool(request);
    }

    pub fn reject_computer_tool(&self, request: ComputerToolRequest, reason: String) {
        self.inner.reject_computer_tool(request, reason);
    }

    pub fn apply_options(&self, options: SessionOptions) -> bool {
        self.apply_options_with_cancellation(options, &|| false)
    }

    pub fn apply_options_with_cancellation(
        &self,
        options: SessionOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> bool {
        if cancelled() {
            return false;
        }
        let Some(mut applied) = self.lock_options_until_cancelled(cancelled) else {
            return false;
        };
        if cancelled() {
            return false;
        }
        if applied.as_ref() == Some(&options) {
            return true;
        }
        let success = self
            .inner
            .apply_options_with_cancellation(options.clone(), cancelled);
        *applied = success.then_some(options);
        success
    }

    pub fn rollback(&self, turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
        self.inner.rollback(turns)
    }

    pub fn fork(&self, turns_to_remove: usize) -> anyhow::Result<ProviderResumeCursor> {
        self.inner.fork(turns_to_remove)
    }
}

/// How a launch's scoped `goddard-agent` surface reached a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentSurfaceDelivery {
    /// The provider ignored `options.agent` — nothing is on `PATH`, so the
    /// session must not be told the CLI exists.
    Absent,
    /// The env or shim is in place but nothing told the model — first-prompt
    /// context carries the instruction instead.
    #[default]
    Silent,
    /// The driver announced it through a provider-native channel: a launch
    /// flag, a config-registered instruction file, or an attached
    /// instruction entry.
    Announced,
}

/// Called synchronously around one final, nonblocking native enqueue. Driver
/// decorators must complete their preparation before forwarding this gate.
/// A successful gate invokes the supplied action exactly once; rejection
/// returns an error without invoking it. Neither callback may be retained.
pub type EnqueueGate<'a> = dyn Fn(&mut dyn FnMut()) -> anyhow::Result<()> + 'a;

/// The user stopped this request before its native input was submitted.
/// Decorators must preserve this distinction from an uncertain send failure.
#[derive(Debug)]
pub struct EnqueueStopped;

impl std::fmt::Display for EnqueueStopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("this request was stopped before provider execution")
    }
}

impl std::error::Error for EnqueueStopped {}

pub trait DriverControl: Send + Sync {
    /// Default adapters cannot deliver exact persistent Boss instructions.
    /// This must never fall back to `prompt` or synthesize a receipt.
    fn submit_coordinator_package(
        &self,
        _package: &waku_boss::coordinator_contract::CoordinatorPackage,
        attempt: &waku_boss::rotation_continuity::ContinuityAttempt,
    ) -> waku_boss::coordinator_contract::PackageOutcome {
        waku_boss::coordinator_contract::PackageOutcome::DefinitivelyNotAccepted(attempt.clone())
    }

    /// No authoritative lost-ack query is implemented by current adapters.
    fn reconcile_coordinator_package(
        &self,
        _attempt: &waku_boss::rotation_continuity::ContinuityAttempt,
    ) -> waku_boss::coordinator_contract::PackageOutcome {
        waku_boss::coordinator_contract::PackageOutcome::Unknown
    }

    /// Absence means enforcement is unsupported, including alternate surfaces.
    fn coordinator_policy_enforced(&self) -> bool {
        false
    }

    /// A qualified broker must hold a hard-cap reservation across activation.
    /// Local runtime IDs and free-slot arithmetic are not reservation evidence.
    /// Current launch paths cannot supply this contract; replacement stays paused.
    fn coordinator_replacement_capacity(
        &self,
    ) -> Option<waku_boss::guarded_lifecycle::ReplacementCapacity> {
        None
    }

    /// No current launch route shares a durable replacement pool with all
    /// employee/alternate admissions. Do not supply a broker until it does.
    fn coordinator_replacement_broker(
        &self,
    ) -> Option<waku_boss::replacement_lease::ReplacementBroker> {
        None
    }

    fn coordinator_startup_observation(
        &self,
    ) -> Option<waku_boss::provider_budget::StartupBudgetEvidence> {
        None
    }

    fn prompt(&self, prompt: String);
    /// `prompt` already carries the attachments' `@`-mention text; transports
    /// with a native attachment channel send them structurally too, and the
    /// rest fall back to the mention text alone.
    fn prompt_with_attachments(&self, prompt: String, _attachments: Vec<MessageAttachment>) {
        self.prompt(prompt);
    }
    fn prompt_with_gate(
        &self,
        prompt: String,
        attachments: Vec<MessageAttachment>,
        gate: &EnqueueGate<'_>,
    ) -> anyhow::Result<()> {
        let mut input = Some((prompt, attachments));
        gate(&mut || {
            let (prompt, attachments) = input.take().expect("one native prompt enqueue");
            self.prompt_with_attachments(prompt, attachments);
        })
    }
    fn steer_with_gate(&self, prompt: String, gate: &EnqueueGate<'_>) -> anyhow::Result<()> {
        let mut input = Some(prompt);
        gate(&mut || self.steer(input.take().expect("one native steer enqueue")))
    }
    fn supports_steer(&self) -> bool {
        false
    }
    /// Most drivers place `goddard-agent` on the session's `PATH` without
    /// telling the model — [`AgentSurfaceDelivery::Silent`]. Providers with a
    /// native instruction channel report `Announced`; a provider that drops
    /// the launch env reports `Absent`.
    fn agent_surface_delivery(&self) -> AgentSurfaceDelivery {
        AgentSurfaceDelivery::Silent
    }
    /// Deliver a steering message to the running turn. Implementations report
    /// the outcome asynchronously through `DriverEvent::SteerAccepted` or
    /// `DriverEvent::SteerRejected`.
    fn steer(&self, _prompt: String) {}
    fn cancel(&self);
    /// Signal teardown before detached dropping, so a replacement can wait
    /// for the old provider process instead of racing its writer.
    fn begin_shutdown(&self) {}
    fn cancel_computer_use(&self) {}
    fn computer_use_available(&self) -> bool {
        false
    }
    fn reload_mcp_servers(&self) {}

    fn refresh_background_work(&self) {}
    fn stop_background_work(&self, _key: BackgroundWorkKey, _control_id: String) {}
    fn respond(&self, request_id: String, option_id: String);
    fn respond_user_input(&self, _request_id: String, _answers: Vec<UserInputAnswer>) {}
    /// Whether clarify/dismiss actions should be offered on user-input
    /// prompts. Off by default — a transport without the semantics would
    /// show dead buttons.
    fn supports_user_input_actions(&self) -> bool {
        false
    }
    fn clarify_user_input(&self, _request_id: String, _content: String) {}
    fn cancel_user_input(&self, _request_id: String) {}
    /// Providers without persisted goals ignore the request; the UI only
    /// offers goal controls where the provider reports one.
    fn goal(&self, _operation: GoalOperation) {}
    /// Ask the provider to compact the session's context. The default sends
    /// the provider's own `/compact` command text, reusing each transport's
    /// existing slash-command routing (registry commands, harness commands,
    /// stream-json user messages). Transports with a dedicated compact RPC
    /// override it.
    fn compact(&self) {
        self.prompt("/compact".to_owned());
    }
    /// Remove the provider-side record of this session. Only headless
    /// launches (memory distillation) ask — the default is a no-op for
    /// providers with no known delete mechanism or nothing left behind.
    fn delete_provider_session(&self) {}
    fn run_computer_tool(&self, _request: ComputerToolRequest) {}
    fn reject_computer_tool(&self, _request: ComputerToolRequest, _reason: String) {}
    /// Applies changed turn options to the live session, returning whether the
    /// transport could do it without being restarted. A `false` answer is the
    /// driver asking to be torn down and recreated with the new options.
    fn apply_options(&self, _options: SessionOptions) -> bool {
        false
    }
    /// Adapters with confirmation waits can wake and abort them on Stop.
    fn apply_options_with_cancellation(
        &self,
        options: SessionOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> bool {
        !cancelled() && self.apply_options(options)
    }
    fn rollback(&self, turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>>;
    fn fork(&self, _turns_to_remove: usize) -> anyhow::Result<ProviderResumeCursor> {
        anyhow::bail!("conversation forking is not supported by this provider transport")
    }
}

pub struct DriverStartOptions {
    pub binary: PathBuf,
    pub cwd: PathBuf,
    pub mode: RuntimeMode,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub service_tier: Option<String>,
    pub context_window: Option<String>,
    pub agent_preset: Option<String>,
    pub computer_use_enabled: bool,
    /// Computer Use's session-owned resources are prepared by the daemon so
    /// its stdio server can be described in the same launch spec as HTTP
    /// integrations.
    pub computer_use_runtime: Option<ComputerUseRuntime>,
    /// The scoped agent surface for this launch: the per-session token,
    /// daemon address, and `goddard-agent` CLI location. The daemon fills this
    /// in when `agent_tools_enabled` is on; it never crosses the wire, so no
    /// client can mint itself a credential by setting it.
    pub agent: Option<crate::agent::AgentLaunchEnv>,
    /// The session carries transcript history worth a scoped read —
    /// suspended prior providers or a side-chat parent — so the daemon mints
    /// the agent credential for the read surface even when the cross-task
    /// agent tools are off. The credential still reads only this session and
    /// its side-chat parent; the flag only says the launch has a use for it.
    pub read_own_transcript: bool,
    /// Named subagent definitions the driver injects at launch through its
    /// harness's own mechanism. Launch-time only — no transport can
    /// re-inject mid-session, which is why this is not a `SessionOptions`
    /// field.
    pub subagents: Option<waku_protocol::model::SubagentSpec>,
    /// Provider-neutral MCP servers composed by the daemon for this launch.
    pub mcp_servers: Vec<McpServerSpec>,
    /// ACP reports its HTTP MCP support during initialization. The daemon
    /// records that capability so file delivery can switch to session scope.
    pub http_mcp_capability_recorder: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    pub provider_cursor: Option<ProviderResumeCursor>,
    /// The configured evaluation backend, snapshotted at session start.
    /// `Auto`-mode permission requests for providers without their own
    /// reviewer route through it; `None` keeps the ask-the-user fallback.
    /// Daemon-owned — never crosses the wire.
    pub eval: Option<waku_protocol::eval::EvalSettings>,
    /// When `Some`, the provider CLI runs inside this session's shuru VM and
    /// the driver spawns it through the sandbox JSON-RPC channel instead of a
    /// local `std::process::Command`. Daemon-owned — never crosses the wire.
    pub sandbox: Option<Arc<crate::sandbox::ShuruVm>>,
    /// When `model` cannot be matched against what the provider advertises,
    /// run on the provider's current/default model instead of reporting the
    /// selection as an error. Headless launches (memory distillation) set
    /// this so a stale stored pick cannot sink the run. Daemon-owned — never
    /// crosses the wire.
    pub allow_model_fallback: bool,
    /// The provider-side session is a throwaway: never persisted, synced, or
    /// resumable. Headless launches (memory distillation) set this so a
    /// background chore cannot surface in the provider's own clients — Codex
    /// threads otherwise sync to the ChatGPT app. Transports that cannot
    /// honor it still get the session deleted at teardown. Only meaningful
    /// on a fresh session. Daemon-owned — never crosses the wire.
    pub ephemeral: bool,
}

/// The subset of `DriverStartOptions` a user can change without starting a new
/// task. Transports that carry these per turn can absorb a change in place;
/// the rest have to be restarted.
pub use waku_protocol::model::SessionOptions;

/// A cloud-environment session: no local process, no VM — the driver owns
/// a remote task's lifecycle through the provider's hosted API or CLI.
pub fn start_cloud(
    provider: ProviderKind,
    options: DriverStartOptions,
    events: DriverEventSender,
) -> anyhow::Result<DriverHandle> {
    Ok(DriverHandle::from_control(Arc::new(
        cloud::CloudDriver::start(provider, options, events)?,
    )))
}

/// Only a verified local Codex thread can carry an employee assignment.
pub fn start_employee(
    options: DriverStartOptions,
    events: DriverEventSender,
    read_only: bool,
    still_authorized: Box<dyn Fn() -> bool + Send>,
) -> anyhow::Result<(DriverHandle, String)> {
    let (driver, effort) =
        codex::CodexDriver::start_employee(options, events, read_only, still_authorized)?;
    Ok((DriverHandle::from_control(Arc::new(driver)), effort))
}

/// Only a verified Codex runtime can dispatch a Boss Chat investigation.
pub fn start_chat_investigation(
    options: DriverStartOptions,
    events: DriverEventSender,
) -> anyhow::Result<DriverHandle> {
    let driver = codex::CodexDriver::start_investigation(options, events)?;
    Ok(DriverHandle::from_control(Arc::new(driver)))
}

pub fn start_local(
    provider: ProviderKind,
    options: DriverStartOptions,
    events: DriverEventSender,
) -> anyhow::Result<DriverHandle> {
    let inner: Arc<dyn DriverControl> = match provider {
        ProviderKind::Codex => Arc::new(codex::CodexDriver::start(options, events)?),
        ProviderKind::Pi => Arc::new(pi::PiDriver::start(pi::PiFlavor::Pi, options, events)?),
        ProviderKind::OhMyPi => {
            Arc::new(pi::PiDriver::start(pi::PiFlavor::OhMyPi, options, events)?)
        }
        // Cursor, Devin, Fx, Grok, Kimi Code, Droid, and Goose all serve a
        // long-lived ACP session, which is the only way their Supervised mode
        // can actually ask the user rather than silently forcing or denying.
        ProviderKind::Antigravity
        | ProviderKind::Cursor
        | ProviderKind::Devin
        | ProviderKind::Fx
        | ProviderKind::Grok
        | ProviderKind::Kimi
        | ProviderKind::Droid
        | ProviderKind::Goose => Arc::new(acp::AcpDriver::start(provider, options, events)?),
        ProviderKind::DeepSeek => Arc::new(deepseek::DeepSeekDriver::start(options, events)?),
        // OpenCode is not a per-workspace server: one adopted background
        // service carries every workspace, and every Goddard task rides its one
        // event stream.
        ProviderKind::OpenCode => Arc::new(opencode::OpenCodeDriver::start(options, events)?),
        // Muse is the same shape but Goddard owns the host: one `muse serve`
        // multiplexes every session's MSP view over a single stdio connection.
        ProviderKind::Muse => Arc::new(muse::MuseDriver::start(options, events)?),
        // Claude serves a realtime stream of user messages on stdin — the same
        // transport the Agent SDK drives — which is what lets its Supervised
        // mode ask rather than decide alone.
        ProviderKind::Claude => Arc::new(claude::ClaudeDriver::start(options, events)?),
        // Amp reads newline-delimited user messages on stdin and stays alive
        // until stdin closes, so it too serves the whole conversation.
        ProviderKind::Amp => Arc::new(amp::AmpDriver::start(options, events)?),
        // Copilot's official SDK owns the CLI's server-mode lifecycle and its
        // JSON-RPC session; the driver bridges it onto a dedicated Tokio
        // runtime since the SDK's process and transport code is Tokio-native.
        ProviderKind::Copilot => Arc::new(copilot::CopilotDriver::start(options, events)?),
    };
    Ok(DriverHandle::from_control(inner))
}

#[cfg(all(test, unix))]
#[path = "tests/configured_options.rs"]
mod configured_options_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_events_coalesce_wakes_without_dropping_payloads() {
        let (wake, wakes) = smol::channel::bounded(1);
        let (events, received) = event_channel(wake);

        events.send(DriverEvent::TextDelta("one".into())).unwrap();
        events.send(DriverEvent::TextDelta("two".into())).unwrap();

        assert_eq!(wakes.try_recv(), Ok(()));
        assert!(matches!(
            wakes.try_recv(),
            Err(smol::channel::TryRecvError::Empty)
        ));
        assert!(matches!(received.try_recv(), Ok(DriverEvent::TextDelta(text)) if text == "one"));
        assert!(matches!(received.try_recv(), Ok(DriverEvent::TextDelta(text)) if text == "two"));
    }
    #[test]
    fn configured_options_guard_wait_can_be_stopped_before_its_owner_releases() {
        struct Control(Arc<std::sync::atomic::AtomicUsize>);
        impl DriverControl for Control {
            fn prompt(&self, _: String) {
                panic!("no provider input expected");
            }
            fn cancel(&self) {}
            fn respond(&self, _: String, _: String) {}
            fn rollback(&self, _: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
                Ok(None)
            }
            fn apply_options(&self, _: SessionOptions) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                true
            }
        }
        for prompt in [true, false] {
            let updates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let options = SessionOptions {
                mode: RuntimeMode::Ask,
                model: Some("initial".into()),
                reasoning_effort: None,
                service_tier: None,
                context_window: None,
            };
            let driver = DriverHandle::from_control(Arc::new(Control(updates.clone())))
                .with_initial_options(options.clone());
            let held = driver.prepare_prompt_options(options.clone()).unwrap();
            let contender = driver.clone();
            let cancelled = AtomicBool::new(false);
            let (entered, entering) = crossbeam_channel::bounded(1);
            let (finished, completion) = crossbeam_channel::bounded(1);
            let (early, stopped) = std::thread::scope(|scope| {
                let cancelled = &cancelled;
                let attempt = scope.spawn(move || {
                    let checks = std::sync::atomic::AtomicUsize::new(0);
                    let is_cancelled = || {
                        if checks.fetch_add(1, Ordering::Relaxed) == 0 {
                            entered.send(()).unwrap();
                            // Force entry into lock admission even if the test
                            // thread signals Stop before this callback returns.
                            false
                        } else {
                            cancelled.load(Ordering::Acquire)
                        }
                    };
                    let mut selected = options;
                    selected.model = Some("next".into());
                    let stopped = if prompt {
                        contender
                            .prepare_prompt_options_with_cancellation(selected, &is_cancelled)
                            .is_err_and(|error| error.is::<EnqueueStopped>())
                    } else {
                        !contender.apply_options_with_cancellation(selected, &is_cancelled)
                    };
                    finished.send(stopped).unwrap();
                });
                entering
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                cancelled.store(true, Ordering::Release);
                let early = completion
                    .recv_timeout(std::time::Duration::from_millis(250))
                    .ok();
                // Always release and join before asserting, also on regression.
                drop(held);
                let stopped = early.unwrap_or_else(|| {
                    completion
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap()
                });
                attempt.join().unwrap();
                (early.is_some(), stopped)
            });
            assert!(
                early,
                "Stop waited for the configuration guard owner (prompt={prompt})"
            );
            assert!(stopped);
            assert_eq!(updates.load(Ordering::Relaxed), 0);
        }
    }
}
